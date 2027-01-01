// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czy stacja nadaje i co wolno przy otwartym oknie (`v1.6.0` 7A).

use super::*;
use crate::core::i18n::Language;
use crate::core::ingest::adif_file::ImportMarker;
use crate::core::log_compare::Comparison;
use crate::digital::wsjtx::WsjtxStatus;
use crate::gui::clublog_view::CardList;
use crate::gui::ptt_input::{PttActionSource, PttDispatchOutcome, PttIntent};
use crate::gui::services_view::GapsList;
use crate::gui::state::toast::ToastQueue;
use egui::{Event, Key, Modifiers};
use std::time::{Duration, Instant};

fn shown(app: &SpLogApp) -> String {
    let toasts = app.gui.chrome.toasts.iter();
    toasts
        .map(|toast| toast.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn wsjtx_state(tx_enabled: bool, transmitting: bool) -> WsjtxMessage {
    WsjtxMessage::Status(Box::new(WsjtxStatus {
        id: "WSJT-X".to_string(),
        dial_freq: 14_074_000,
        mode: "FT8".to_string(),
        tx_enabled,
        transmitting,
        ..WsjtxStatus::default()
    }))
}

/// Stan WSJT-X, który kończy się na emisji: bez pól nadawania.
fn short_state() -> WsjtxMessage {
    let mut packet = Vec::new();
    for number in [0xadbc_cbda_u32, 3, 1] {
        packet.extend_from_slice(&number.to_be_bytes());
    }
    let text = |packet: &mut Vec<u8>, text: &str| {
        packet.extend_from_slice(&u32::try_from(text.len()).unwrap().to_be_bytes());
        packet.extend_from_slice(text.as_bytes());
    };
    text(&mut packet, "WSJT-X");
    packet.extend_from_slice(&14_074_000_u64.to_be_bytes());
    text(&mut packet, "FT8");
    crate::digital::wsjtx::parse_packet(&packet).expect("a short status is accepted")
}

/// Nadające WSJT-X: wiedzą o tym profile, alerty i następne nadawania.
#[tokio::test]
async fn v160_7a_a_transmitting_wsjtx_means_the_station_transmits() {
    let (_dir, mut app, mut rx) = s8_app();
    app.gui.appearance.language = Language::En;
    let (runtime, _rigs) = crate::cat::test_support::scripted_station(&["rig-a"]).await;
    app.cat.runtime = runtime;
    app.ptt.gates = s17a_open_gates();
    s8_feed(&mut app, vec![wsjtx_state(false, false)]);
    assert!(!app.is_transmitting() && !app.may_be_transmitting());
    s8_feed(&mut app, vec![wsjtx_state(true, true)]);
    assert!(app.is_transmitting() && app.may_be_transmitting());

    // Żadne nadawanie z tego programu nie zaczyna się na tle nadawania WSJT-X.
    app.gui.chrome.toasts = ToastQueue::default();
    let on = app.dispatch_ptt(PttActionSource::ScreenButton, PttIntent::RequestOn);
    assert_eq!(on, PttDispatchOutcome::RefusedBusy);
    assert!(shown(&app).contains("WSJT-X is transmitting now"));
    app.config.cw.keyer.kind = crate::core::cw_keyer_settings::CwKeyerKind::SerialDtr;
    let keyer = crate::cat::cw_keyer::spawn_line_keyer(V141NoLines, app.config.cw.keyer.clone());
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(keyer);
    app.send_cw("CQ");
    let queued = &app.gui.dialogs.cw_terminal_dialog.buffer.queued_text;
    assert_eq!(queued.len(), 0);

    // Zatrzymać wolno zawsze.
    app.stop_transmission(PttActionSource::ScreenButton);
    assert_eq!(s8_sent(&mut rx).len(), 1);
}

/// Krótki pakiet bez pól nadawania: nie wiadomo, czy program nadaje. To nie jest „zatrzymano”.
#[test]
fn v160_7a_a_short_wsjtx_state_is_unknown_and_confirms_nothing() {
    let (_dir, mut app, _rx) = s8_app();
    app.gui.appearance.language = Language::En;
    s8_feed(&mut app, vec![wsjtx_state(true, true)]);
    app.halt_wsjtx(None, false);
    s8_feed(&mut app, vec![short_state()]);
    assert!(!app.is_transmitting(), "it is not known");
    assert!(app.may_be_transmitting(), "it is not known");
    app.gui.chrome.toasts = ToastQueue::default();
    app.follow_wsjtx_commands(Instant::now() + Duration::from_secs(60));
    let warning = "It is not known whether WSJT-X stopped transmitting. Check it in that program.";
    assert_eq!(shown(&app), warning);

    // Pełny stan po zatrzymaniu potwierdza je, a krótki później niczego nie odwołuje.
    app.halt_wsjtx(None, false);
    s8_feed(&mut app, vec![wsjtx_state(false, false), short_state()]);
    app.gui.chrome.toasts = ToastQueue::default();
    app.follow_wsjtx_commands(Instant::now() + Duration::from_secs(60));
    assert_eq!(shown(&app), "");
}

type Flag = fn(&mut SpLogApp) -> bool;
type Open = fn(&mut SpLogApp);

/// Pytania z 1.6: czekają na decyzję, więc blokują nadawanie jak pozostałe okna.
const QUESTIONS: &[(&str, Open, Flag)] = &[
    (
        "fldigi",
        |app| {
            app.digital.fldigi.fetch = Some(crate::gui::state::fldigi::FldigiFetch {
                form_call: "SP6INA".to_string(),
                questions: vec![(
                    crate::gui::state::fldigi::FormField::Name,
                    "Jan".to_string(),
                )],
                rest: Vec::new(),
            });
        },
        |app| app.digital.fldigi.fetch.is_some(),
    ),
    (
        "first upload",
        |app| {
            app.online.first_upload = Some(crate::gui::online_sync_upload::FirstUpload {
                target: crate::core::upload_plan::UploadTarget::Lotw,
                journal: crate::core::upload_plan::JournalId::new(&app.active_journal.id)
                    .expect("journal id"),
                unsent: 3,
                date: String::new(),
            });
        },
        |app| app.online.first_upload.is_some(),
    ),
];

/// Okna robocze z 1.6: operator trzyma je otwarte w trakcie łączności.
const WORK: &[(&str, Open, Flag)] = &[
    (
        "spot_alerts_window",
        |app| app.cluster.alerts.window.open = true,
        |app| app.cluster.alerts.window.open,
    ),
    (
        "calendar_window",
        |app| app.calendar.open = true,
        |app| app.calendar.open,
    ),
    (
        "data_sources_window",
        |app| app.feeds.window = true,
        |app| app.feeds.window,
    ),
    (
        "antenna_compare_window",
        |app| app.hearing.compare.window = true,
        |app| app.hearing.compare.window,
    ),
    (
        "tx_status_window",
        |app| app.cat.tx_window.open(),
        |app| app.cat.tx_window.is_open(),
    ),
    (
        "confirm_gaps",
        |app| app.online.services.gaps = Some(GapsList::default()),
        |app| app.online.services.gaps.is_some(),
    ),
    (
        "clublog_cards",
        |app| app.online.clublog.cards = Some(CardList::default()),
        |app| app.online.clublog.cards.is_some(),
    ),
    (
        "log_compare",
        |app| {
            app.online.confirm.comparison = Some(crate::gui::log_compare_view::CompareResult {
                journal: app.active_journal.id.clone(),
                comparison: Comparison::default(),
                wavelog: None,
            });
        },
        |app| app.online.confirm.comparison.is_some(),
    ),
    (
        "confirm_result",
        |app| {
            app.online.confirm.result = Some(crate::gui::confirm_fetch_view::ConfirmResult {
                service: crate::core::confirm_sync::ConfirmService::Qrz,
                journal: app.active_journal.id.clone(),
                done: None,
                pending: Vec::new(),
            });
        },
        |app| app.online.confirm.result.is_some(),
    ),
    (
        "adif_import_window",
        |app| app.runtime.adif_import.interrupted = Some(ImportMarker::default()),
        |app| app.runtime.adif_import.interrupted.is_some(),
    ),
];

fn desk() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<Event>) {
    let mut output = ctx.run_ui(s17g_input(events), |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        app.render_advanced_module_windows(ui.ctx());
        crate::gui::tx_status_window::render_tx_status_window(app, ui.ctx());
    });
    output.textures_delta.clear();
}

/// Pełne naciśnięcie: bez puszczenia egui uznałoby następne za powtórzenie.
fn tap(key: Key, modifiers: Modifiers) -> Vec<Event> {
    let mut release = key_press(key, modifiers);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    vec![key_press(key, modifiers), release]
}

fn ptt_on(ctx: &egui::Context, app: &mut SpLogApp) -> bool {
    app.ptt.last_outcome = None;
    let keys = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    frame(ctx, app, tap(Key::F7, keys));
    app.ptt.last_outcome.is_some()
}

fn ptt_off(ctx: &egui::Context, app: &mut SpLogApp) -> bool {
    app.ptt.last_outcome = None;
    frame(ctx, app, tap(Key::F7, Modifiers::COMMAND));
    let by_key = app.ptt.last_outcome.take();
    let by_button = app.dispatch_ptt(PttActionSource::ScreenButton, PttIntent::RequestOff);
    // Bramki przepuściły OFF, a stacja właśnie odbiera.
    by_key == Some(PttDispatchOutcome::NotTransmitting)
        && by_button == PttDispatchOutcome::NotTransmitting
}

fn click(ctx: &egui::Context, app: &mut SpLogApp, pos: egui::Pos2) {
    let press = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(ctx, app, vec![Event::PointerMoved(pos), press(true)]);
    frame(ctx, app, vec![press(false)]);
}

#[test]
fn v160_7a_a_question_blocks_transmitting_and_esc_closes_it() {
    for (name, open, is_open) in QUESTIONS {
        let mut app = desk();
        let ctx = egui::Context::default();
        frame(&ctx, &mut app, Vec::new());
        assert!(ptt_on(&ctx, &mut app), "{name}: nothing is open");
        open(&mut app);
        app.online.show_online_sync_window = *name == "first upload";
        app.entry.callsign = "K1ABC".to_string();
        assert!(app.any_modal_open(), "{name}");
        for _ in 0..3 {
            frame(&ctx, &mut app, Vec::new());
        }
        assert!(!ptt_on(&ctx, &mut app), "{name}: ON is blocked");
        assert!(app.ptt.gates.modal_open, "{name}: also for the buttons");
        assert!(ptt_off(&ctx, &mut app), "{name}: OFF always works");
        let esc = tap(Key::Escape, Modifiers::NONE);
        frame(&ctx, &mut app, esc);
        assert!(!is_open(&mut app), "{name}: Esc closes the question");
        assert_eq!(app.entry.callsign, "K1ABC", "{name}: the form stays");
        if *name == "first upload" {
            assert!(app.online.show_online_sync_window, "only the top window");
        }
    }
}

#[test]
fn v160_7a_a_work_window_blocks_the_keyboard_only_while_it_is_in_use() {
    for (name, open, is_open) in WORK {
        let mut app = desk();
        let ctx = egui::Context::default();
        frame(&ctx, &mut app, Vec::new());
        app.entry.callsign = "K1ABC".to_string();
        open(&mut app);
        for _ in 0..3 {
            frame(&ctx, &mut app, Vec::new());
        }
        // Świeżo otwarte okno leży na wierzchu.
        assert!(!ptt_on(&ctx, &mut app), "{name}: ON from the keyboard");
        assert!(ptt_off(&ctx, &mut app), "{name}: OFF always works");
        assert!(!app.ptt.gates.modal_open, "{name}: the buttons still work");

        // Kliknięcie obok: okno zostaje otwarte i już nie przeszkadza.
        let id = egui::Id::new(*name);
        let rect = ctx
            .memory(|m| m.area_rect(id))
            .expect("the window is drawn");
        let outside = [
            egui::pos2(3.0, 3.0),
            egui::pos2(1277.0, 3.0),
            egui::pos2(3.0, 897.0),
        ];
        let outside = outside.into_iter().find(|pos| !rect.contains(*pos));
        click(&ctx, &mut app, outside.expect("some free place"));
        assert!(is_open(&mut app), "{name}");
        assert!(ptt_on(&ctx, &mut app), "{name}: the window is not in use");

        // Kliknięcie w pasek tytułu: znowu w użyciu, a `Esc` zamyka je, nie formularz.
        let rect = ctx.memory(|m| m.area_rect(id)).unwrap();
        click(&ctx, &mut app, rect.left_top() + egui::vec2(40.0, 12.0));
        assert!(!ptt_on(&ctx, &mut app), "{name}: in use again");
        let esc = tap(Key::Escape, Modifiers::NONE);
        frame(&ctx, &mut app, esc);
        assert!(!is_open(&mut app), "{name}: Esc closes the window on top");
        assert_eq!(app.entry.callsign, "K1ABC", "{name}: the form stays");
        assert!(ptt_on(&ctx, &mut app), "{name}: closed");
    }
}

/// Pytanie, które pojawiło się nad oknem roboczym, zamyka się pierwsze.
#[test]
fn v160_7a_esc_closes_the_window_on_top_first() {
    let mut app = desk();
    let ctx = egui::Context::default();
    WORK[0].1(&mut app);
    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new());
    }
    QUESTIONS[0].1(&mut app);
    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new());
    }
    let esc = || tap(Key::Escape, Modifiers::NONE);
    frame(&ctx, &mut app, esc());
    assert!(!QUESTIONS[0].2(&mut app));
    assert!(WORK[0].2(&mut app));
}

/// Czym jest okno dla nadawania z klawiatury i dla `Esc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Pytanie, edytor albo ustawienia: [`SpLogApp::any_modal_open`].
    Blocks,
    /// Okno robocze: blokuje tylko w użyciu.
    Work,
    /// Panel pulpitu albo narzędzie używane w trakcie łączności; niczego nie blokuje.
    Panel,
}
use Kind::{Blocks, Panel, Work};

/// Każde okno programu ma swoje miejsce. Nowe okno: dopisz je tutaj, a potem do
/// `any_modal_open` i `close_top_modal` albo do okien roboczych.
const WINDOWS: &[(&str, &[Kind])] = &[
    ("advanced_filter.rs", &[Blocks]),
    ("antenna_compare_view.rs", &[Work]),
    ("app_adif_import.rs", &[Work]),
    ("app_chrome.rs", &[Blocks, Blocks, Blocks, Blocks]),
    ("app_crash.rs", &[Panel]),
    ("app_entry_command.rs", &[Blocks]),
    ("astronomy_dialog.rs", &[Blocks]),
    ("awards_matrix.rs", &[Panel]),
    ("bandmap.rs", &[Panel, Panel]),
    ("bandplan_editor.rs", &[Blocks]),
    ("bulk_window.rs", &[Blocks]),
    ("calendar_view.rs", &[Work]),
    ("cat_diagnostics.rs", &[Panel]),
    ("cat_settings.rs", &[Blocks]),
    ("changelog.rs", &[Blocks, Blocks]),
    ("clublog_view.rs", &[Work]),
    ("clubs_editor.rs", &[Blocks]),
    ("cluster_panel.rs", &[Panel, Blocks]),
    ("command_palette.rs", &[Blocks]),
    ("confirm_fetch_view.rs", &[Work]),
    ("contest.rs", &[Blocks, Panel]),
    ("csv_export_dialog.rs", &[Blocks]),
    ("cw_macros.rs", &[Panel]),
    ("cw_terminal.rs", &[Panel]),
    ("data_sources_view.rs", &[Work]),
    ("find_duplicates.rs", &[Blocks, Blocks]),
    ("fldigi_panel.rs", &[Blocks]),
    // Otwiera się samo w trakcie pracy, więc nie może zabrać klawiszy nadawania ani `Esc`.
    ("foreign_qso_window.rs", &[Panel]),
    ("history_window.rs", &[Blocks, Blocks, Blocks]),
    ("iota_browser.rs", &[Blocks]),
    ("journal_manager.rs", &[Blocks]),
    ("js8_panel.rs", &[Panel]),
    ("log_check_window.rs", &[Blocks]),
    ("log_compare_view.rs", &[Work]),
    ("logbook_table.rs", &[Panel, Blocks, Blocks, Blocks]),
    ("manual_time_view.rs", &[Blocks]),
    ("marketplace.rs", &[Blocks]),
    ("menu/mod.rs", &[Blocks]),
    ("mini_hud.rs", &[Panel]),
    ("multi_op_window.rs", &[Blocks]),
    ("online_sync.rs", &[Blocks]),
    ("open_call_window.rs", &[Blocks]),
    ("operator_assistant.rs", &[Panel]),
    ("photo_viewer.rs", &[Blocks]),
    ("plugin_manager.rs", &[Blocks]),
    ("prefix_manager.rs", &[Blocks]),
    ("profile_links_ui.rs", &[Blocks]),
    ("qsl_designer.rs", &[Blocks]),
    ("qsl_manager.rs", &[Blocks]),
    ("qso_entry.rs", &[Panel]),
    ("reference_fields.rs", &[Blocks]),
    ("removal.rs", &[Blocks]),
    ("satellites.rs", &[Panel]),
    ("send_spot.rs", &[Blocks]),
    ("services_view.rs", &[Work]),
    ("shortcuts_window.rs", &[Blocks]),
    ("solar_panel.rs", &[Panel]),
    ("sota_dialog.rs", &[Blocks]),
    ("spot_alert_window.rs", &[Work]),
    ("states_browser.rs", &[Blocks]),
    ("station_ledger.rs", &[Panel]),
    ("station_profiles.rs", &[Blocks]),
    ("statistics.rs", &[Panel]),
    ("theme_customizer.rs", &[Blocks]),
    ("tx_status_window.rs", &[Work]),
    ("upload_queue_view.rs", &[Blocks]),
    ("user_manual.rs", &[Blocks]),
    ("vfo_panel.rs", &[Panel]),
    ("voice_keyer.rs", &[Panel]),
    ("welcome_wizard.rs", &[Blocks, Blocks, Blocks]),
    ("wol_dialog.rs", &[Blocks]),
    ("workspace_pages.rs", &[Blocks]),
    ("workspace_profiles.rs", &[Blocks]),
    ("world_map.rs", &[Panel]),
    ("wsjtx_window.rs", &[Panel]),
    ("wspr_panel.rs", &[Panel]),
];

fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("source file").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn v160_7a_every_window_is_on_one_of_the_lists() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gui");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let needle = concat!("Window::", "new(");
    let mut found = std::collections::BTreeMap::new();
    for path in files {
        let name = path.strip_prefix(&root).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        let text = std::fs::read_to_string(&path).unwrap();
        let count = text.matches(needle).count();
        if count > 0 && !name.ends_with("_tests.rs") {
            found.insert(name, count);
        }
    }
    let listed = WINDOWS
        .iter()
        .map(|(name, kinds)| ((*name).to_string(), kinds.len()))
        .collect();
    assert_eq!(found, listed, "put the new window on one of the lists");
    let work = WINDOWS.iter().flat_map(|(_, kinds)| kinds.iter());
    let work = work.filter(|kind| **kind == Work).count();
    assert_eq!(work, WORK.len(), "each work window is checked above");
}
