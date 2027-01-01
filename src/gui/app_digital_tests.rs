// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Programy cyfrowe w aplikacji (`v1.6.0` #4, `4A`): formularz, lista wywołujących, polecenia.

use super::*;
use crate::digital::js8call::Js8CallState;

fn js8_state(dial_freq_hz: u64) -> Js8CallState {
    Js8CallState {
        connected: true,
        dial_freq_hz,
        ..Js8CallState::default()
    }
}

fn form(app: &SpLogApp) -> (&str, &str, u64) {
    (
        &app.entry.band,
        &app.entry.mode,
        app.cat.rig_state.frequency_hz,
    )
}

/// `4A` commit 1 pkt 4: stan JS8Call powtarza się co chwilę i nie przestawia wpisu.
#[test]
fn v160_4a_js8call_changes_the_form_only_when_it_retunes() {
    let (_dir, mut app) = s7_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.digital.js8call_state_rx = Some(rx);
    let feed = |app: &mut SpLogApp, dial| {
        tx.send(js8_state(dial)).unwrap();
        app.poll_js8call();
    };
    feed(&mut app, 14_078_000);
    assert_eq!(form(&app), ("20m", "JS8", 14_078_000));

    app.entry.mode = "SSB".to_string();
    app.entry.band = "40m".to_string();
    feed(&mut app, 14_078_000);
    assert_eq!(
        (form(&app).0, form(&app).1),
        ("40m", "SSB"),
        "a repeated state"
    );

    app.entry.callsign = "K1ABC".to_string();
    feed(&mut app, 21_078_000);
    assert_eq!((form(&app).0, form(&app).1), ("40m", "SSB"), "while typing");
    app.entry.callsign.clear();
    app.poll_js8call();
    assert_eq!(form(&app), ("15m", "JS8", 21_078_000), "after the entry");
}

/// Prawdziwy odczyt z radia ma pierwszeństwo przed częstotliwością z programu (`3.12`/`3.13`).
#[test]
fn v160_4a_a_real_radio_reading_beats_the_program() {
    let (_dir, mut app) = s7_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.digital.js8call_state_rx = Some(rx);
    app.update_cat_state_from_telemetry(
        crate::cat::hamlib::RigState {
            frequency_hz: 14_080_000,
            mode: "USB".to_string(),
            connected: true,
            ..app.cat.rig_state.clone()
        },
        false,
    );
    tx.send(js8_state(14_078_000)).unwrap();
    app.poll_js8call();
    assert_eq!(form(&app), ("20m", "JS8", 14_080_000), "only the mode");
    app.entry.mode = "USB".to_string();
    tx.send(js8_state(7_078_000)).unwrap();
    app.poll_js8call();
    assert_eq!(form(&app), ("20m", "USB", 14_080_000), "another radio");
}

fn wsjtx_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::wsjtx_window::render_wsjtx_window(app, ui.ctx());
}

/// `4A` commit 2 pkt 2: dwie instancje na różnych pasmach nie przestawiają wpisu na zmianę.
#[tokio::test]
async fn v160_4a_two_instances_do_not_fight_over_the_form() {
    let (_dir, mut app, _rx) = s8_app();
    let both = || {
        vec![
            s8_status("WSJT-X", 14_074_000),
            s8_status("WSJT-X - 2", 7_074_000),
        ]
    };
    s8_feed(&mut app, both());
    app.entry.band = "20m".to_string();
    app.entry.mode = "SSB".to_string();
    for _ in 0..3 {
        s8_feed(&mut app, both());
        assert_eq!((form(&app).0, form(&app).1), ("20m", "SSB"));
    }

    app.entry.callsign = "K1ABC".to_string();
    s8_feed(&mut app, vec![s8_status("WSJT-X", 21_074_000)]);
    assert_eq!((form(&app).0, form(&app).1), ("20m", "SSB"), "while typing");
    app.entry.callsign.clear();
    s8_feed(&mut app, both()[1..].to_vec());
    assert_eq!(form(&app), ("15m", "FT8", 21_074_000), "after the entry");
}

/// `4A` commit 2 pkt 3: wciśnięcie na jednym wierszu i puszczenie po dopisaniu dekodu nie może
/// wysłać `Reply` do innej stacji.
#[tokio::test]
async fn v160_4a_a_new_decode_under_the_pointer_never_answers_another_station() {
    let (_dir, mut app, mut rx) = s8_app();
    app.config.wsjtx.highlight = false;
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    let wanted = s8_decode("WSJT-X", "CQ SP9ABC JO90");
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(wanted.clone()),
        ],
    );
    let lang = app.gui.appearance.language;
    let reply = crate::core::i18n::tr(crate::core::i18n::key::WSJTX_REPLY, lang);
    let ctx = egui::Context::default();
    let mut view = wsjtx_view;
    s17g_warm_up(&ctx, &mut app, &mut view);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
    let at = s17g_text_rects(&shapes, reply)[0].center();
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(at)],
        &mut view,
    );
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(at, true)], &mut view);
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ K1OTHER FN42"))],
    );
    s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(at, false)], &mut view);
    let expected = WsjtxOutgoing {
        client_id: "WSJT-X".to_string(),
        packet: wsjtx_proto::encode_reply(&wanted, 0),
    };
    assert_eq!(s8_sent(&mut rx), vec![expected], "the pressed station");
}

/// Klatka okna WSJT-X; zwraca narysowane kształty.
fn wsjtx_frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    s17g_frame(ctx, app, events, &mut wsjtx_view)
}

fn station_status(id: &str, dx_call: &str, enabled: bool, transmitting: bool) -> WsjtxMessage {
    let WsjtxMessage::Status(mut status) = s8_status(id, 14_074_000) else {
        unreachable!()
    };
    status.dx_call = dx_call.to_string();
    status.tx_enabled = enabled;
    status.transmitting = transmitting;
    WsjtxMessage::Status(status)
}

fn text(key: crate::core::i18n::Key) -> &'static str {
    crate::core::i18n::tr(key, crate::core::i18n::Language::Pl)
}

/// Aplikacja z jednym CQ od `SP9ABC` w podanej instancji; zwraca numer dekodu.
fn with_cq(
    id: &str,
) -> (
    tempfile::TempDir,
    Box<SpLogApp>,
    crate::digital::wsjtx_queue::CommandReceiver,
    u64,
) {
    let (dir, mut app, rx) = s8_app();
    app.gui.appearance.language = crate::core::i18n::Language::Pl;
    app.config.wsjtx.highlight = false;
    s8_feed(
        &mut app,
        vec![
            station_status(id, "", false, false),
            WsjtxMessage::Decode(s8_decode(id, "CQ SP9ABC JO90")),
        ],
    );
    let number = app.digital.wsjtx.decodes[0].number;
    (dir, app, rx, number)
}

/// Skutek `Reply` pochodzi ze stanu tej instancji, a przy braku nadawania okno mówi, co sprawdzić.
#[tokio::test]
async fn v160_4a_the_window_shows_what_the_reply_really_did() {
    use crate::digital::wsjtx_effect::ReplyOutcome;
    for (id, statuses, wait, expected, words) in [
        (
            "WSJT-X",
            vec![(true, false)],
            0,
            ReplyOutcome::Accepted,
            "zacznie",
        ),
        (
            "WSJT-X",
            vec![(true, false), (true, true)],
            0,
            ReplyOutcome::Transmitting,
            "nadaje",
        ),
        (
            "WSJT-X",
            vec![(false, false)],
            2,
            ReplyOutcome::SetOnly,
            "Enable Tx",
        ),
        (
            "WSJT-X",
            vec![],
            4,
            ReplyOutcome::NoReaction,
            "Accept UDP requests",
        ),
        (
            "JTDX",
            vec![],
            4,
            ReplyOutcome::NoReaction,
            "Accept UDP Reply messages",
        ),
    ] {
        let (_dir, mut app, mut rx, number) = with_cq(id);
        app.reply_to_wsjtx_decode(number);
        assert_eq!(s8_sent(&mut rx).len(), 1);
        for (enabled, transmitting) in statuses {
            s8_feed(
                &mut app,
                vec![station_status(id, "SP9ABC", enabled, transmitting)],
            );
        }
        let later = std::time::Instant::now() + std::time::Duration::from_secs(wait);
        app.follow_wsjtx_commands(later);
        let reply = app.digital.wsjtx.reply.as_ref().unwrap();
        assert_eq!(reply.outcome, expected, "{id}");
        let shown = crate::gui::app::app_wsjtx::reply_text(reply, app.gui.appearance.language);
        assert!(shown.contains(words) && shown.contains("SP9ABC"), "{shown}");
        assert_eq!(s8_sent(&mut rx).len(), 0, "no second reply");
    }
}

/// Gdy radio nadaje albo stan nadajnika jest nieznany, `Reply` nie wychodzi i jest powód.
#[tokio::test]
async fn v160_4a_no_reply_while_splogbook_transmits() {
    let (_dir, mut app, mut rx, number) = with_cq("WSJT-X");
    let pending = app.cat.runtime.hold_pending_tx_request();
    app.reply_to_wsjtx_decode(number);
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
    assert!(app.digital.wsjtx.reply.is_none());
    let reason = text(crate::core::i18n::key::DIGITAL_TX_BUSY);
    let toasts = &app.gui.chrome.toasts;
    assert!(toasts.iter().any(|t| t.message.contains(reason)));
    // Zatrzymanie nadawania działa zawsze.
    app.halt_wsjtx(Some("WSJT-X"), false);
    assert_eq!(s8_sent(&mut rx).len(), 1);
    drop(pending);
    app.reply_to_wsjtx_decode(number);
    assert_eq!(s8_sent(&mut rx).len(), 1);
}

/// Setki stanów i dekodów, zmiana listy i ponowne połączenie nie wysyłają żadnego `Reply`.
#[tokio::test]
async fn v160_4a_nothing_but_the_operator_makes_the_program_transmit() {
    let (_dir, mut app, mut rx) = s8_app();
    app.config.cluster_spots.wsjtx_cq_spots = true;
    let ctx = egui::Context::default();
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    for round in 0..60 {
        let mut messages = vec![station_status("WSJT-X", "SP9ABC", round % 2 == 0, false)];
        for n in 0..10 {
            let message = format!("CQ SP{}A{} JO90", n, char::from(b'A' + (round % 26) as u8));
            messages.push(WsjtxMessage::Decode(s8_decode("WSJT-X", &message)));
        }
        if round % 20 == 19 {
            messages.push(WsjtxMessage::Close {
                id: "WSJT-X".to_string(),
            });
        }
        s8_feed(&mut app, messages);
        wsjtx_frame(&ctx, &mut app, Vec::new());
    }
    let kinds: std::collections::BTreeSet<Option<u32>> = s8_sent(&mut rx)
        .iter()
        .map(WsjtxOutgoing::packet_type)
        .collect();
    let harmless = [3, 7, 13].map(Some).into();
    assert!(kinds.is_subset(&harmless), "{kinds:?}");
}

/// Lista stoi pod wskaźnikiem i mówi, że są nowe dekody; po odjechaniu pokazuje je.
#[tokio::test]
async fn v160_4a_the_list_stands_while_it_is_pointed_at() {
    let (_dir, mut app, _rx, _) = with_cq("WSJT-X");
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    let ctx = egui::Context::default();
    for _ in 0..3 {
        wsjtx_frame(&ctx, &mut app, Vec::new());
    }
    let shapes = wsjtx_frame(&ctx, &mut app, Vec::new());
    let row = s17g_text_rects(&shapes, "CQ SP9ABC JO90")[0];
    wsjtx_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(row.center())],
    );
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ K1NEW FN42"))],
    );
    let shapes = wsjtx_frame(&ctx, &mut app, Vec::new());
    assert_eq!(s17g_text_rects(&shapes, "CQ SP9ABC JO90")[0], row);
    assert_eq!(s17g_text_rects(&shapes, "CQ K1NEW FN42"), []);
    let held = text(crate::core::i18n::key::WSJTX_LIST_HELD);
    assert_eq!(s17g_text_rects(&shapes, held).len(), 1);
    let away = egui::Event::PointerMoved(egui::pos2(1270.0, 890.0));
    wsjtx_frame(&ctx, &mut app, vec![away]);
    let shapes = wsjtx_frame(&ctx, &mut app, Vec::new());
    assert_eq!(s17g_text_rects(&shapes, "CQ K1NEW FN42").len(), 1);
    assert_eq!(s17g_text_rects(&shapes, held), []);
}

/// Zatrzymanie: przycisk przy instancji, polecenie z palety dla wybranej albo wszystkich,
/// ostrzeżenie, gdy program dalej ma włączone nadawanie.
#[tokio::test]
async fn v160_4a_transmission_can_always_be_stopped() {
    let (_dir, mut app, mut rx, _) = with_cq("WSJT-X");
    s8_feed(&mut app, vec![station_status("JTDX", "", true, true)]);
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    let ctx = egui::Context::default();
    let mut view = wsjtx_view;
    s17g_warm_up(&ctx, &mut app, &mut view);
    // Instancje są ułożone według nazwy: pierwsza to JTDX.
    let label = text(crate::core::i18n::key::WSJTX_HALT);
    s17g_click_text(&ctx, &mut app, label, 0, &mut view);
    let halt = |id: &str, finish| WsjtxOutgoing {
        client_id: id.to_string(),
        packet: wsjtx_proto::encode_halt_tx(id, finish),
    };
    assert_eq!(s8_sent(&mut rx), [halt("JTDX", false)]);

    app.digital.wsjtx.selected = Some("WSJT-X".to_string());
    app.halt_selected_wsjtx(true);
    assert_eq!(s8_sent(&mut rx), [halt("WSJT-X", true)]);
    app.digital.wsjtx.selected = None;
    app.halt_selected_wsjtx(false);
    assert_eq!(
        s8_sent(&mut rx),
        [halt("JTDX", false), halt("WSJT-X", false)]
    );

    // WSJT-X się zatrzymał, JTDX milczy.
    let _ = std::mem::take(&mut app.gui.chrome.toasts);
    s8_feed(&mut app, vec![station_status("WSJT-X", "", false, false)]);
    let later = std::time::Instant::now() + std::time::Duration::from_secs(5);
    app.follow_wsjtx_commands(later);
    let toasts: Vec<&str> = app
        .gui
        .chrome
        .toasts
        .iter()
        .map(|t| t.message.as_str())
        .collect();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert!(toasts[0].starts_with("JTDX "), "{toasts:?}");
}

/// Zatrzymanie nie ma wzorcowego klawisza, a wybrany działa także podczas pisania w polu.
/// Przytrzymanie klawisza nie powtarza polecenia.
#[tokio::test]
async fn v160_4a_the_stop_shortcut_works_while_typing() {
    use crate::gui::shortcuts::{AppAction, ConflictPolicy, ModalPolicy};
    let (_dir, mut app, mut rx, _) = with_cq("WSJT-X");
    let mut prefs = crate::core::shortcuts::ShortcutPrefs::default();
    for (action, key) in [
        (AppAction::HaltDigitalTx, "Ctrl+Shift+F9"),
        (AppAction::FinishDigitalTx, "Ctrl+Shift+F10"),
    ] {
        let registry = &app.gui.shortcuts.registry;
        assert_eq!(registry.label_for_action(action), None, "no default key");
        assert!(!action.transmits());
        let id = action.id().to_string();
        prefs.changes.insert(id, vec![key.to_string()]);
    }
    let chosen = crate::gui::app::app_shortcuts::load_shortcuts(&prefs);
    assert_eq!(chosen.rejected, []);
    for binding in chosen.registry.bindings() {
        if matches!(
            binding.action,
            AppAction::HaltDigitalTx | AppAction::FinishDigitalTx
        ) {
            assert_eq!(binding.conflict_policy, ConflictPolicy::AllowInTextEditing);
            assert_eq!(binding.modal_policy, ModalPolicy::Allow);
        }
    }
    app.gui.shortcuts = chosen;
    let ctx = egui::Context::default();
    let mut text = String::new();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        ui.text_edit_singleline(&mut text).request_focus();
    };
    s17g_warm_up(&ctx, &mut app, &mut view);
    let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let down = key_press(egui::Key::F9, modifiers);
    s17g_frame(&ctx, &mut app, vec![down.clone()], &mut view);
    for _ in 0..20 {
        s17g_frame(&ctx, &mut app, vec![down.clone()], &mut view);
    }
    let sent = s8_sent(&mut rx);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].is_halt());
}

/// Każda kontrolka okna ma nazwę w każdym języku, a przyciski mówią, której stacji dotyczą.
#[tokio::test]
async fn v160_4a_the_window_is_named_for_a_screen_reader() {
    let (_dir, mut app, _rx, number) = with_cq("WSJT-X");
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    s8_feed(&mut app, vec![station_status("JTDX", "", true, true)]);
    app.reply_to_wsjtx_decode(number);
    for lang in crate::core::i18n::Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, wsjtx_view);
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        let buttons = tree.names_with_role(egui::accesskit::Role::Button);
        for name in ["CQ SP9ABC JO90", "JTDX", "WSJT-X"] {
            assert!(buttons.iter().any(|b| b.ends_with(name)), "{buttons:?}");
        }
    }
}

/// Dekody powtórzone na prośbę uzupełniają listę, ale nie są spotami ani alertami.
#[tokio::test]
async fn v160_4a_replayed_decodes_only_fill_the_list() {
    let (_dir, mut app, mut rx) = s8_app();
    let plugins = tempfile::tempdir().unwrap();
    std::fs::write(
        plugins.path().join("decode.rhai"),
        "fn on_wsjtx_decode(call_sign, grid, snr, freq_hz, message, is_cq, mark) { notify(\"decode\"); }",
    )
    .unwrap();
    app.config.plugins_enabled = true;
    app.services.plugin_engine.set_enabled(true);
    app.services.plugin_engine.load_dir(plugins.path());
    app.config.cluster_spots.wsjtx_cq_spots = true;
    app.config.wsjtx.highlight = false;
    let mut replayed = s8_decode("WSJT-X", "CQ SP9ABC JO90");
    replayed.is_new = false;
    let feed = vec![
        s8_status("WSJT-X", 14_074_000),
        WsjtxMessage::Decode(replayed.clone()),
        WsjtxMessage::Decode(replayed.clone()),
    ];
    let _ = std::mem::take(&mut app.gui.chrome.toasts);
    s8_feed(&mut app, feed);
    assert_eq!(app.digital.wsjtx.decodes.len(), 1, "no doubles");
    assert!(app.cluster.spots.is_empty() && app.gui.chrome.toasts.is_empty());
    let timeout = std::time::Duration::from_secs(10);
    assert!(app.services.plugin_engine.wait_idle(timeout));
    let notices = app.services.plugin_engine.drain_notifications();
    assert!(notices.is_empty(), "no hook");
    replayed.is_new = true;
    replayed.message = "CQ SP9XYZ JO90".to_string();
    s8_feed(&mut app, vec![WsjtxMessage::Decode(replayed)]);
    assert_eq!(app.cluster.spots.len(), 1, "a new decode is a spot");
    assert!(app.services.plugin_engine.wait_idle(timeout));
    assert_eq!(app.services.plugin_engine.drain_notifications().len(), 1);
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
}

/// Nadaje inna instancja niż pytana: odmowa z nazwami wszystkich, które nadają. Własne
/// nadawanie pytanej i dawny stan instancji, która umilkła, nie przeszkadzają (`RG-1-MED-02`).
#[tokio::test]
async fn v160_7c_another_wsjtx_instance_that_transmits_refuses_the_reply() {
    let (_dir, mut app, mut rx, number) = with_cq("WSJT-X");
    s8_feed(
        &mut app,
        vec![
            station_status("WSJT-X", "", true, true),
            station_status("WSJT-X - B", "", true, true),
            station_status("JTDX", "", true, true),
        ],
    );
    app.gui.chrome.toasts = crate::gui::state::toast::ToastQueue::default();
    app.reply_to_wsjtx_decode(number);
    assert_eq!(s8_sent(&mut rx).len(), 0, "another program transmits");
    let shown: Vec<_> = app.gui.chrome.toasts.iter().collect();
    assert!(shown[0].message.contains("JTDX, WSJT-X - B"), "{shown:?}");

    s8_feed(
        &mut app,
        vec![
            station_status("WSJT-X - B", "", false, false),
            station_status("JTDX", "", false, false),
        ],
    );
    app.reply_to_wsjtx_decode(number);
    assert_eq!(s8_sent(&mut rx).len(), 1, "only the asked one transmits");
}

/// Pytany program kluczuje jedno radio, a nadają dwa: drugie nadaje z czego innego.
#[tokio::test]
async fn v160_7c_a_second_transmitting_radio_refuses_the_reply() {
    let (_dir, mut app, mut rx, number) = with_cq("WSJT-X");
    let (runtime, rigs) = crate::cat::test_support::scripted_station(&["rig-a", "rig-b"]).await;
    app.cat.runtime = runtime;
    s8_feed(&mut app, vec![station_status("WSJT-X", "", true, true)]);
    for (radios, replies) in [(1, 1), (2, 0)] {
        let transmits = &rigs[radios - 1].1.transmits;
        transmits.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        app.reply_to_wsjtx_decode(number);
        assert_eq!(s8_sent(&mut rx).len(), replies, "{radios} transmit");
    }
}

/// Instancja, która umilkła w trakcie nadawania, nie blokuje pozostałych bez końca.
#[test]
fn v160_7c_a_silent_wsjtx_instance_does_not_block_the_others() {
    let (_dir, mut app, mut rx, number) = with_cq("WSJT-X");
    s8_feed(&mut app, vec![station_status("JTDX", "", true, true)]);
    let long_ago = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(120));
    let heard = &mut app.digital.wsjtx.heard;
    heard.insert(
        "JTDX".to_string(),
        long_ago.expect("the computer runs longer"),
    );
    app.reply_to_wsjtx_decode(number);
    assert_eq!(s8_sent(&mut rx).len(), 1);
}
