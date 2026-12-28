// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Profil układu z radiem, kluczem i wtyczkami oraz porządki `F-MED-13`, `V160-L8`
//! i referencje ze spotu (`v1.6.0` #2, `2B`).

use super::app_profiles::ProfileAnswer;
use super::entry_commands::{Desk, Place};
use super::*;
use crate::core::cw_keyer_settings::CwKeyerKind;
use crate::core::i18n::{Language, key, tr};
use crate::core::profile_links::{SetChange, SetKind};
use crate::core::station::{WorkspaceFile, WorkspaceProfile};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::profile_links_ui::{question_lines, render_profile_question};
use crate::gui::workspace_profiles::{
    capture_profile, parse_workspace_file, render_workspace_profiles_window,
};
use egui::{Event, Key, Modifiers};
use std::time::Duration;

const EN: Language = Language::En;

fn use_rig(app: &mut SpLogApp, id: &str, port: u16, enabled: bool) {
    let rig = pr20_tci_rig(id, port, enabled);
    app.config.cat_station = pr20_app(vec![rig]).config.cat_station.take();
}

fn rig_id(app: &SpLogApp) -> &str {
    app.config.cat_station.as_ref().unwrap().rigs[0].id.as_str()
}

/// Radio `home` w użyciu, zestawy `Home` i `Field` oraz profil wskazujący `Field`.
fn station_with_two_radios() -> (tempfile::TempDir, Box<SpLogApp>, WorkspaceProfile) {
    let (dir, mut app) = s7_app();
    app.gui.appearance.language = EN;
    use_rig(&mut app, "field", v160_closed_port(), true);
    app.config.cw.keyer.wpm = 14;
    app.cw.macros[0] = "FIELD MACRO".to_string();
    app.save_station_set(SetKind::Cat, "Field");
    app.save_station_set(SetKind::Cw, "Field");
    use_rig(&mut app, "home", v160_closed_port(), true);
    app.config.cw.keyer.wpm = 30;
    app.cw.macros[0] = "HOME MACRO".to_string();
    app.save_station_set(SetKind::Cat, "Home");
    app.save_station_set(SetKind::Cw, "Home");
    let mut profile = capture_profile(&app, "Portable");
    profile.cat_profile = Some("Field".to_string());
    profile.cw_profile = Some("Field".to_string());
    app.config.workspace_profiles.push(profile.clone());
    (dir, app, profile)
}

fn toasts(app: &SpLogApp) -> String {
    let all = app.gui.chrome.toasts.iter();
    all.map(|toast| toast.message.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<Event>) -> A11yTree {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1300.0, 1000.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        render_workspace_profiles_window(app, ui.ctx());
        crate::gui::plugin_manager::render_plugin_manager(app, ui.ctx());
        render_profile_question(app, ui.ctx());
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

/// Bez połączenia zmieniają się same ustawienia: nic się samo nie włącza.
#[tokio::test]
async fn v160_2b_a_profile_asks_and_does_not_connect_by_itself() {
    let (_dir, mut app, profile) = station_with_two_radios();
    app.request_profile(&profile);
    let question = app.gui.profiles.question.clone().expect("it asks first");
    assert_eq!(rig_id(&app), "home", "nothing changed before the answer");
    let lines = question_lines(&question, false, true, EN).join("\n");
    for expected in ["CAT set: Home → Field", "CW set: Home → Field"] {
        assert!(lines.contains(expected), "{lines}");
    }
    app.answer_profile_question(ProfileAnswer::Cancel);
    assert_eq!(rig_id(&app), "home");

    app.request_profile(&profile);
    app.answer_profile_question(ProfileAnswer::LayoutOnly);
    assert_eq!((rig_id(&app), app.config.cw.keyer.wpm), ("home", 30));

    app.request_profile(&profile);
    app.answer_profile_question(ProfileAnswer::Switch);
    assert_eq!((rig_id(&app), app.config.cw.keyer.wpm), ("field", 14));
    assert_eq!(app.cw.macros[0], "FIELD MACRO");
    assert!(app.cat.start_rx.is_none() && !app.cat.connected);
    assert!(app.gui.profiles.reconnect_cw.is_none());
    // Drugi raz nie ma czego zmieniać, więc nie ma pytania.
    app.request_profile(&profile);
    assert_eq!(app.gui.profiles.question, None);

    // Profil bez wskazań i strona pulpitu nie ruszają radia.
    let plain = capture_profile(&app, "Plain");
    app.request_profile(&plain);
    assert_eq!(app.gui.profiles.question, None);
    assert_eq!(rig_id(&app), "field");
}

/// Włączone połączenie wraca z nowym radiem, a stara sesja jest zamknięta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_2b_the_connection_comes_back_with_the_new_radio() {
    let (_dir, mut app, profile) = station_with_two_radios();
    app.config.cw.keyer.kind = CwKeyerKind::Hamlib;
    // Klucz przez `rigctld` nadaje przez radio Hamlib ze stacji.
    let rig = &mut app.config.cat_station.as_mut().unwrap().rigs[0];
    rig.id = crate::cat::routing::RigId::new("rig-1").unwrap();
    rig.backend = crate::cat::config::RigBackendConfig::Hamlib(crate::cat::config::HamlibConfig {
        auto_start_rigctld: false,
        port: v160_closed_port(),
        ..Default::default()
    });
    app.save_station_set(SetKind::Cw, "Home");
    let (old, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
    app.cat.runtime = old;
    app.cat.connected = true;
    app.connect_cw_keyer();
    assert!(app.gui.dialogs.cw_terminal_dialog.keyer.is_some());

    app.request_profile(&profile);
    app.answer_profile_question(ProfileAnswer::Switch);
    assert!(
        !app.cat.connected,
        "disconnected until the new radio starts"
    );
    assert!(app.gui.dialogs.cw_terminal_dialog.keyer.is_none());
    assert!(app.gui.profiles.reconnect_cw.is_some());
    assert_eq!(rig_id(&app), "field");

    let ctx = egui::Context::default();
    let until = std::time::Instant::now() + SETTLE;
    while !app
        .cat
        .runtime
        .snapshot()
        .rigs
        .keys()
        .any(|id| id.as_str() == "field")
    {
        assert!(std::time::Instant::now() < until, "CAT started again");
        app.poll_cat_outcomes();
        app.poll_profile_switch(&ctx);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    app.poll_profile_switch(&ctx);
    assert_eq!(
        app.gui.profiles.reconnect_cw, None,
        "the keyer was opened again"
    );
    let sent = log.lock().unwrap().clone();
    let keyed = |command: &String| command.contains("SetPtt") && command.contains("true");
    assert!(!sent.iter().any(keyed), "{sent:?}");
    app.shutdown_cw_keyer(Duration::from_millis(500));
    app.stop_cat_service();
}

/// Kryterium: podczas nadawania przełączenie jest odrzucane.
#[tokio::test]
async fn v160_2b_a_profile_is_refused_while_transmitting() {
    let (_dir, mut app, profile) = station_with_two_radios();
    let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
    app.cat.runtime = runtime;
    app.cat.connected = true;
    app.request_profile(&profile);
    app.cat.rig_state.ptt = true;
    assert!(app.may_be_transmitting());
    log.lock().unwrap().clear();
    app.answer_profile_question(ProfileAnswer::Switch);
    assert_eq!((rig_id(&app), app.config.cw.keyer.wpm), ("home", 30));
    assert!(app.cat.connected, "the connection stays");
    assert!(
        app.gui.profiles.question.is_some(),
        "the question stays open"
    );
    assert!(toasts(&app).contains(tr(key::WS_LINKS_TRANSMITTING, EN)));
    assert_eq!(*log.lock().unwrap(), Vec::<String>::new());

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let _ = frame(&ctx, &mut app, Vec::new());
    let tree = frame(&ctx, &mut app, Vec::new());
    let click = tree.click_events(tr(key::WS_LINKS_SWITCH, EN));
    let _ = frame(&ctx, &mut app, click);
    assert!(app.gui.profiles.question.is_some(), "the button is off");
    assert_eq!(rig_id(&app), "home");
    app.cat.rig_state.ptt = false;
    assert!(!app.may_be_transmitting());
}

/// Brakujący zestaw i radio, które się nie uruchamia, dają komunikat, a nie inne radio.
#[tokio::test]
async fn v160_2b_a_missing_set_or_a_failed_start_never_picks_another_radio() {
    let (_dir, mut app, mut profile) = station_with_two_radios();
    profile.cat_profile = Some("Gone".to_string());
    profile.cw_profile = None;
    app.request_profile(&profile);
    let question = app.gui.profiles.question.clone().unwrap();
    assert_eq!(question.changes.cat, SetChange::Missing("Gone".into()));
    app.answer_profile_question(ProfileAnswer::Switch);
    assert_eq!(rig_id(&app), "home");
    assert!(
        toasts(&app).contains("no set named Gone"),
        "{}",
        toasts(&app)
    );

    // Zestaw z wyłączonym radiem przy włączonym połączeniu.
    let keep = app.config.cat_station.clone();
    use_rig(&mut app, "disabled", 9, false);
    app.save_station_set(SetKind::Cat, "Disabled");
    app.config.cat_station = keep;
    app.cat.connected = true;
    profile.cat_profile = Some("Disabled".to_string());
    app.request_profile(&profile);
    app.answer_profile_question(ProfileAnswer::Switch);
    assert_eq!(
        rig_id(&app),
        "disabled",
        "no silent return to the old radio"
    );
    assert!(!app.cat.connected);
    assert!(app.cat.test_result.is_some(), "the CAT window says why");
    let shown = toasts(&app);
    assert!(shown.contains(tr(key::CAT_NO_ENABLED_RIG, EN)), "{shown}");
}

/// Kryterium: plik układu od innej osoby niczego nie przełącza bez potwierdzenia.
#[tokio::test]
async fn v160_2b_links_from_a_file_wait_for_a_confirmation() {
    let (_dir, mut app, mut sent) = station_with_two_radios();
    // Nadawca nie może oznaczyć wskazań jako potwierdzonych.
    sent.links_unconfirmed = false;
    sent.cat_profile = Some("Home".to_string());
    sent.cw_profile = Some("Home".to_string());
    let text = serde_json::to_string(&WorkspaceFile {
        version: WorkspaceFile::CURRENT_VERSION,
        workspace: sent,
    })
    .unwrap();
    assert!(!text.contains("HOME MACRO") && !text.contains("127.0.0.1"));
    let received = parse_workspace_file(&text).unwrap();
    assert!(received.links_unconfirmed);
    app.config.workspace_profiles = vec![received.clone()];
    app.request_profile(&received);
    let question = app.gui.profiles.question.clone();
    let question = question.expect("asks even though the same sets are in use");
    assert!(question.changes.unconfirmed);
    app.answer_profile_question(ProfileAnswer::LayoutOnly);
    assert!(app.config.workspace_profiles[0].links_unconfirmed);
    app.request_profile(&received);
    app.answer_profile_question(ProfileAnswer::Switch);
    assert!(!app.config.workspace_profiles[0].links_unconfirmed);
}

/// Zgoda dotyczy tylko tego, co było na liście.
#[tokio::test]
async fn v160_2b_a_change_behind_the_question_is_shown_again() {
    let (_dir, mut app, profile) = station_with_two_radios();
    app.request_profile(&profile);
    app.config.station_sets.cat.clear();
    app.answer_profile_question(ProfileAnswer::Switch);
    let question = app.gui.profiles.question.clone().expect("asked again");
    assert_eq!(question.changes.cat, SetChange::Missing("Field".into()));
    assert_eq!((rig_id(&app), app.config.cw.keyer.wpm), ("home", 30));
}

/// Wtyczki włączane osobno: wyłączona nie dostaje zdarzeń, a pozostałe działają.
#[tokio::test]
async fn v160_2b_a_profile_switches_single_plugins() {
    let (dir, mut app, _) = station_with_two_radios();
    for name in ["first", "second"] {
        let text = format!("fn on_band_opened(band) {{ notify(\"{name} \" + band); }}");
        std::fs::write(dir.path().join(format!("{name}.rhai")), text).unwrap();
    }
    let idle = |app: &SpLogApp| {
        let host = &app.services.plugin_engine;
        assert!(host.wait_idle(Duration::from_secs(10)));
    };
    let heard = |app: &SpLogApp| {
        app.services.plugin_engine.run_on_band_opened("20m");
        idle(app);
        let mut heard = app.services.plugin_engine.drain_notifications();
        heard.sort();
        heard
    };
    app.services.plugin_engine.set_enabled(true);
    app.services.plugin_engine.load_dir(dir.path());
    idle(&app);
    assert_eq!(heard(&app), ["first 20m", "second 20m"], "as before");

    let mut profile = capture_profile(&app, "Quiet");
    profile.switch_plugins = true;
    profile.enabled_plugins = vec!["second".to_string()];
    app.request_profile(&profile);
    app.answer_profile_question(ProfileAnswer::Switch);
    idle(&app);
    assert_eq!(app.config.disabled_plugins, ["first"]);
    assert_eq!(heard(&app), ["second 20m"]);

    // Ponowne wczytanie katalogu nie włącza wyłączonej wtyczki.
    app.services.plugin_engine.load_dir(dir.path());
    idle(&app);
    assert_eq!(heard(&app), ["second 20m"]);

    // W oknie wtyczek każda ma własny przełącznik o swojej nazwie.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.plugins_ui.show_manager = true;
    let _ = frame(&ctx, &mut app, Vec::new());
    let tree = frame(&ctx, &mut app, Vec::new());
    let _ = frame(&ctx, &mut app, tree.click_events("first"));
    idle(&app);
    assert_eq!(app.config.disabled_plugins, Vec::<String>::new());
    assert_eq!(heard(&app), ["first 20m", "second 20m"]);
}

/// Zapis układu pod tą samą nazwą nie zrywa wskazań radia, klucza i wtyczek.
#[tokio::test]
async fn v160_2b_saving_the_layout_again_keeps_the_links() {
    let (_dir, mut app, _) = station_with_two_radios();
    app.config.workspace_profiles[0].description = "before".to_string();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.gui.windows.show_workspace_profiles_window = true;
    let _ = frame(&ctx, &mut app, Vec::new());
    let name = egui::Id::new("workspace_profile_name_input");
    ctx.data_mut(|data| data.insert_temp(name, "Portable".to_string()));
    let _ = frame(&ctx, &mut app, Vec::new());
    let tree = frame(&ctx, &mut app, Vec::new());
    let save = tree.click_events(tr(key::WS_PROFILES_SAVE_CURRENT_LAYOUT, EN));
    let _ = frame(&ctx, &mut app, save);
    let [stored] = app.config.workspace_profiles.as_slice() else {
        panic!("one profile expected");
    };
    assert_ne!(stored.description, "before", "saved again");
    assert_eq!(stored.cat_profile.as_deref(), Some("Field"));
    assert_eq!(stored.cw_profile.as_deref(), Some("Field"));
}

#[tokio::test]
async fn v160_2b_the_profile_window_has_names_and_esc_closes_the_question() {
    let (_dir, mut app, profile) = station_with_two_radios();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.gui.windows.show_workspace_profiles_window = true;
    app.request_profile(&profile);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let _ = frame(&ctx, &mut app, Vec::new());
        let tree = frame(&ctx, &mut app, Vec::new());
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
    }
    let _ = frame(&ctx, &mut app, s17g_key_tap(Key::Escape, Modifiers::NONE));
    assert_eq!(app.gui.profiles.question, None);
    assert!(app.gui.windows.show_workspace_profiles_window);
    assert_eq!(rig_id(&app), "home");
}

/// `F-MED-13`: przeładowanie i zmiana dziennika nie zostawiają wyników starego dziennika.
#[test]
fn v160_2b_f_med_13_a_new_log_forgets_the_old_results() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = super::change_history::log_with_two(dir.path());
    let fill = |app: &mut SpLogApp| {
        app.gui.dialogs.advanced_filter_dialog.is_filtered_active = true;
        app.gui.windows.awards_detail = Some(crate::gui::state::windows::AwardDetail {
            journal_id: app.active_journal.id.clone(),
            title: String::new(),
            ids: vec![1],
            page: 0,
            sponsor: crate::core::awards::Sponsor::ArrlCq,
        });
        app.log_view.confirm_bulk_delete = true;
        app.duplicates.groups = vec![vec![QsoRecord::new("SP6ABC", "20m", "CW")]];
        app.duplicates.selected_ids.insert(1);
        app.duplicates.status = Some("1".to_string());
    };
    let check = |app: &SpLogApp, what: &str| {
        let filtered = app.gui.dialogs.advanced_filter_dialog.is_filtered_active;
        assert!(!filtered, "{what}: filter");
        assert_eq!(app.gui.windows.awards_detail, None, "{what}: award");
        assert!(!app.log_view.confirm_bulk_delete, "{what}: question");
        assert_eq!(app.duplicates.groups.len(), 0, "{what}: duplicates");
        assert_eq!(app.duplicates.selected_ids.len(), 0, "{what}: selection");
        assert_eq!(app.duplicates.status, None, "{what}: status");
    };
    fill(&mut app);
    app.reload_qsos();
    check(&app, "reload");
    fill(&mut app);
    app.reload_replaced_log();
    check(&app, "restored backup");
    fill(&mut app);
    let journal = app.active_journal.clone();
    app.switch_active_journal(journal);
    check(&app, "journal");
    super::change_history::settle(&mut app);
}

/// `F-MED-13`: status dyplomów i propagacja należą do bieżącego pasma i emisji, kto by ich
/// nie zmienił.
#[test]
fn v160_2b_f_med_13_band_and_mode_refresh_the_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::change_history::start(dir.path());
    app.config.station.gridsquare = "JO81".to_string();
    super::solar::give(&mut app, 150, 2);
    app.entry.callsign = "SP6ABC".to_string();
    app.entry.band = "20m".to_string();
    app.on_callsign_changed();
    app.refresh_slot_status();
    assert!(app.entry.active_award_status.is_some());
    let on_20m = app.entry.active_propagation.clone();
    assert!(on_20m.is_some());

    app.entry.band = "160m".to_string();
    app.refresh_slot_status();
    let on_160m = app.entry.active_propagation.clone();
    app.on_callsign_changed();
    assert_eq!(
        format!("{on_160m:?}"),
        format!("{:?}", app.entry.active_propagation)
    );
    assert_ne!(format!("{on_160m:?}"), format!("{on_20m:?}"));

    // Emisja też należy do stanu. Bez zmiany nic nie jest liczone.
    app.entry.active_award_status = None;
    app.refresh_slot_status();
    assert!(app.entry.active_award_status.is_none(), "nothing changed");
    app.entry.mode = "SSB".to_string();
    app.refresh_slot_status();
    assert!(app.entry.active_award_status.is_some());
}

/// `F-MED-13`: `Ctrl+W` w zawodach czyści też kraj, podpowiedzi i dane poprzedniej stacji.
#[tokio::test]
async fn v160_2b_f_med_13_wiping_in_a_contest_forgets_the_station() {
    let mut desk = Desk::new(Place::Contest).await;
    desk.app.entry.callsign = "SP6ABC".to_string();
    desk.app.on_callsign_changed();
    assert!(desk.app.entry.active_prefix_info.is_some());
    let ctx = desk.ctx.clone();
    let wipe = crate::gui::shortcuts::AppAction::ContestWipeQso;
    desk.app.run_action(&ctx, wipe);
    assert_eq!(desk.app.entry.callsign, "");
    assert!(desk.app.entry.active_prefix_info.is_none());
    assert!(desk.app.entry.active_award_status.is_none());
    assert!(desk.app.entry.suggestions.is_empty());
}

/// `V160-L8`: przycisk `FT8` wysyła do radia to samo co polecenie `FT8`.
#[tokio::test]
async fn v160_2b_l8_the_ft8_button_sends_what_the_command_sends() {
    let mut typed = Desk::new(Place::Form).await;
    typed.enter("FT8");
    let mut pressed = Desk::new(Place::Form).await;
    pressed.app.entry.callsign = "SP6ABC".to_string();
    pressed.app.press_vfo_mode("FT8");
    let wait = Duration::from_millis(100);
    tokio::time::sleep(wait).await;
    let commands = |desk: &Desk| {
        let log = desk.log.lock().unwrap();
        let modes = log.iter().filter(|entry| entry.contains("Mode"));
        modes.cloned().collect::<Vec<_>>()
    };
    let expected = commands(&typed);
    assert_eq!(expected.len(), 1, "{expected:?}");
    assert_eq!(commands(&pressed), expected);
    assert!(!expected[0].contains("FT8"), "{expected:?}");
    assert_eq!(pressed.app.entry.mode, "FT8");
    assert_eq!(pressed.app.entry.callsign, "SP6ABC", "the callsign stays");
    assert!(pressed.app.is_vfo_mode("FT8") && !pressed.app.is_vfo_mode("CW"));
    pressed.app.press_vfo_mode("CW");
    assert!(pressed.app.is_vfo_mode("CW") && !pressed.app.is_vfo_mode("FT8"));
}

/// Referencje ze spotu znikają po zmianie znaku na inny; wpisane ręcznie zostają.
#[test]
fn v160_2b_spot_references_belong_to_the_spotted_station() {
    let (_dir, mut app) = s7_app();
    let mut spot = v160_spot("K0TST", 14_250.0, "20m");
    spot.comment = "POTA US-0001".to_string();
    let tune = |app: &mut SpLogApp| {
        app.entry.callsign = "K0TST".to_string();
        app.on_callsign_changed();
        app.apply_spot_award_refs(&spot);
        assert_eq!(app.entry.pota, "US-0001");
    };
    let call = |app: &mut SpLogApp, text: &str| {
        app.entry.callsign = text.to_string();
        app.on_callsign_changed();
    };
    tune(&mut app);
    call(&mut app, "k0tst ");
    assert_eq!(app.entry.pota, "US-0001", "the same station");
    call(&mut app, "SP6ABC");
    assert_eq!(app.entry.pota, "");

    tune(&mut app);
    app.entry.pota = "US-0002".to_string();
    app.entry.sota = "W7O/CN-001".to_string();
    call(&mut app, "SP6ABC");
    assert_eq!(app.entry.pota, "US-0002", "corrected by the operator");
    assert_eq!(app.entry.sota, "W7O/CN-001", "typed by the operator");
}
