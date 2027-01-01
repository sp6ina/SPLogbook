// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okna, które nie udają danych, i nagrania, które mają właściciela (`v1.6.0` `7B`).

use super::change_history::{log_with_two, settle, station, stored};
use super::*;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::log_index::loader::steps;
use crate::gui::a11y::audit::{A11yTree, capture};
use crate::gui::state::satellite::SatelliteFix;
use crate::gui::state::windows::AwardDetail;
use crate::media::audio_recorder::{AudioRecorderError, RecordingOwner};
use egui::accesskit::Role;
use std::time::{Duration, Instant};

const EN: Language = Language::En;

fn en(text: Key) -> &'static str {
    tr(text, EN)
}

/// Klatka z drzewem dostępności i czasem do następnej.
fn frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
    draw: fn(&mut SpLogApp, &mut egui::Ui),
) -> (A11yTree, Duration) {
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 1000.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| draw(app, ui));
    output.textures_delta.clear();
    let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let tree = A11yTree::from_update(&output.platform_output.accesskit_update.unwrap());
    (tree, delay)
}

fn click(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    name: &str,
    draw: fn(&mut SpLogApp, &mut egui::Ui),
) {
    for _ in 0..3 {
        frame(ctx, app, Vec::new(), draw);
    }
    let events = frame(ctx, app, Vec::new(), draw).0.click_events(name);
    frame(ctx, app, events, draw);
}

fn last_toast(app: &SpLogApp) -> Option<String> {
    (app.gui.chrome.toasts.latest()).map(|toast| toast.message.clone())
}

fn run_sql(app: &SpLogApp, sql: &str) {
    let sql = sql.to_string();
    let db = &app.services.db;
    db.write_blocking(move |db| db.execute_batch_for_test(&sql))
        .unwrap();
}

fn awards(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::awards_matrix::render_awards_matrix_body(app, ui);
}

fn open_details(app: &mut SpLogApp, ids: Vec<i64>) {
    app.gui.windows.awards_matrix_tab = 4;
    app.gui.windows.awards_detail = Some(AwardDetail {
        journal_id: app.active_journal.id.clone(),
        title: "SP".to_string(),
        ids,
        page: 0,
        sponsor: crate::core::awards::Sponsor::ArrlCq,
    });
}

/// Klatki, aż program przestanie prosić o następną; `false`, gdy prosi bez końca.
fn calms_down(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    draw: fn(&mut SpLogApp, &mut egui::Ui),
) -> bool {
    (0..200).any(|_| frame(ctx, app, Vec::new(), draw).1 > Duration::from_secs(1))
}

/// `G-12-MED-02`: usunięte QSO znika z otwartych szczegółów dyplomu, a okno nie rysuje się bez
/// końca. Po ostatnim szczegóły się zamykają.
#[test]
fn v160_7b_award_details_forget_deleted_qsos_and_stop_drawing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, first) = log_with_two(dir.path());
    let all: Vec<i64> = rows(&mut app).iter().filter_map(|qso| qso.id).collect();
    let second = all.iter().copied().find(|id| *id != first).unwrap();
    open_details(&mut app, all);
    let ctx = egui::Context::default();
    frame(&ctx, &mut app, Vec::new(), awards);
    app.delete_qsos(&[first]).unwrap();
    settle(&mut app);
    assert!(calms_down(&ctx, &mut app, awards), "drawn without end");
    let left = app.gui.windows.awards_detail.as_ref().unwrap();
    assert_eq!(left.ids, [second]);

    app.delete_qsos(&[second]).unwrap();
    settle(&mut app);
    frame(&ctx, &mut app, Vec::new(), awards);
    assert!(app.gui.windows.awards_detail.is_none());
}

/// Baza, której nie da się odczytać, to błąd z „Ponów”, a nie brak QSO ani wieczne „…”.
#[test]
fn v160_7b_unreadable_rows_show_the_reason_and_keep_the_details() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, first) = log_with_two(dir.path());
    app.log.pages.clear();
    run_sql(&app, "ALTER TABLE qso_records RENAME TO hidden_records");
    open_details(&mut app, vec![first]);
    let ctx = egui::Context::default();
    for draw in [awards, crate::gui::logbook_table::render_logbook_body] {
        frame(&ctx, &mut app, Vec::new(), draw);
        let (tree, _) = frame(&ctx, &mut app, Vec::new(), draw);
        let texts = tree.label_texts().join("\n");
        assert!(texts.contains("qso_records"), "the reason: {texts}");
        assert!(calms_down(&ctx, &mut app, draw), "drawn without end");
    }
    let detail = app.gui.windows.awards_detail.as_ref();
    assert_eq!(detail.map(|d| d.ids.clone()), Some(vec![first]));

    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new(), awards);
    }
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), awards);
    let retry = tree.click_events(en(key::COMMON_RETRY));
    run_sql(&app, "ALTER TABLE hidden_records RENAME TO qso_records");
    frame(&ctx, &mut app, retry, awards);
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), awards);
    assert!(tree.has_label("SP6ABC"), "{:?}", tree.label_texts());
    assert!(app.log.page_error.is_none());
}

fn duplicates(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.handle_input_and_shortcuts(ui.ctx());
    crate::gui::find_duplicates::render_find_duplicates_window(app, ui.ctx());
}

fn wait_for_duplicates(ctx: &egui::Context, app: &mut SpLogApp) {
    let start = Instant::now();
    while app.duplicates.search.is_some() {
        frame(ctx, app, Vec::new(), duplicates);
        assert!(start.elapsed() < SETTLE, "the search ends");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Dziennik z parą duplikatów i otwarte okno z jednym zaznaczonym.
fn with_duplicates(dir: &std::path::Path, ctx: &egui::Context) -> (SpLogApp, i64) {
    let (mut app, first) = log_with_two(dir);
    let mut copy = station("SP6ABC", "20m", 269);
    copy.time_on = "121500".to_string();
    let copy = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&copy))
        .unwrap();
    app.reload_qsos();
    settle(&mut app);
    app.duplicates.show_window = true;
    click(ctx, &mut app, en(key::DUPLICATES_SCAN_BTN), duplicates);
    assert!(
        app.duplicates.search.is_some(),
        "searched in the background"
    );
    wait_for_duplicates(ctx, &mut app);
    let found: Vec<Option<i64>> = app.duplicates.groups[0].iter().map(|q| q.id).collect();
    assert!(found.contains(&Some(first)) && found.contains(&Some(copy)));
    app.duplicates.selected_ids.insert(copy);
    (app, copy)
}

/// `G-12-MED-06`: „Znajdź duplikaty” pyta, `Enter` i `Esc` niczego nie usuwają, a usunięte QSO
/// da się cofnąć.
#[test]
fn v160_7b_found_duplicates_are_deleted_after_a_question_and_can_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, copy) = with_duplicates(dir.path(), &ctx);
    let delete = format!("{} (1)", en(key::DUPLICATES_DELETE_BTN));
    for refuse in [egui::Key::Enter, egui::Key::Escape] {
        click(&ctx, &mut app, &delete, duplicates);
        assert!(app.duplicates.confirm_delete, "a question first");
        assert!(stored(&app, copy).is_some());
        for _ in 0..3 {
            frame(&ctx, &mut app, Vec::new(), duplicates);
        }
        let none = egui::Modifiers::NONE;
        frame(&ctx, &mut app, s17g_key_tap(refuse, none), duplicates);
        frame(&ctx, &mut app, Vec::new(), duplicates);
        assert!(!app.duplicates.confirm_delete, "{refuse:?}");
        assert!(app.duplicates.show_window, "{refuse:?}");
        assert!(stored(&app, copy).is_some(), "{refuse:?}");
    }

    click(&ctx, &mut app, &delete, duplicates);
    let yes = format!("🗑 {}", en(key::QSO_DELETE));
    click(&ctx, &mut app, &yes, duplicates);
    assert!(stored(&app, copy).is_none());
    wait_for_duplicates(&ctx, &mut app);
    assert!(app.duplicates.groups.is_empty(), "the list is current");
    settle(&mut app);
    app.perform_undo();
    settle(&mut app);
    assert!(stored(&app, copy).is_some(), "the deletion is undone");
}

/// Wyszukiwanie nie zatrzymuje okna, a wynik z poprzedniego dziennika nie dociera.
#[test]
fn v160_7b_the_search_for_duplicates_does_not_hold_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, _) = with_duplicates(dir.path(), &ctx);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.duplicates.search = Some(receiver);
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), duplicates);
    assert!(tree.has_label(en(key::DUPLICATES_SEARCHING)));
    let delete = format!("{} (1)", en(key::DUPLICATES_DELETE_BTN));
    assert!(tree.is_disabled(&delete), "the list is about to change");
    app.reload_qsos();
    assert!(app.duplicates.search.is_none());
    assert!(sender.send(Ok(Vec::new())).is_err(), "nobody waits for it");
}

fn satellites(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.render_tile_body("satellites", ui);
}

/// `G-13-MED-01`: bez lokatora nie ma położenia satelity ani czym stroić i obracać.
#[tokio::test]
async fn v160_7b_satellites_without_a_locator_have_no_position() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    app.config.station.gridsquare = "JO81".to_string();
    app.refresh_satellite_tracking();
    assert!(app.satellites.fix.is_some());
    for grid in ["", "JO", "??"] {
        app.config.station.gridsquare = grid.to_string();
        app.refresh_satellite_tracking();
        assert_eq!(app.satellites.fix, None, "{grid:?}");
        assert_eq!(app.satellites.passes.len(), 0);
        let ctx = egui::Context::default();
        let (tree, _) = frame(&ctx, &mut app, Vec::new(), satellites);
        let asks = format!("⚠ {}", en(key::GEO_LOCATOR_NEEDED));
        assert!(tree.has_label(&asks), "{:?}", tree.label_texts());
        let tune = format!("📡 {}", en(key::SAT_SET_FREQUENCIES));
        let turn = format!("⌖ {}", en(key::SAT_POINT_ROTOR));
        assert!(tree.is_disabled(&tune) && tree.is_disabled(&turn));
        let texts = tree.label_texts().join("\n");
        assert!(!texts.contains("145.8"), "{texts}");
        assert!(!texts.contains(en(key::SAT_NO_PASSES_24H)), "{texts}");
    }
    let before = app.cat.rig_state.frequency_hz;
    app.tune_satellite_frequencies();
    app.point_rotor_to_satellite();
    assert_eq!(app.cat.rig_state.frequency_hz, before);
    assert!(app.gui.chrome.status_message.is_none());

    app.satellites.fix = Some(SatelliteFix {
        azimuth: 10.0,
        elevation: 20.0,
        range_km: 700.0,
        altitude_km: 420.0,
        downlink_mhz: 145.8,
        uplink_mhz: 437.8,
        rx_doppler_khz: 1.0,
        tx_doppler_khz: 2.0,
    });
    app.tune_satellite_frequencies();
    assert_eq!(app.cat.rig_state.frequency_hz, 145_800_000);
}

/// `D-12-MED-01`, `G-12-MED-03`: Księżyc i Słońce bez lokatora stacji nie mają kierunku.
#[test]
fn v160_7b_astronomy_without_a_locator_gives_no_directions() {
    let ctx = egui::Context::default();
    let shown = |grid: &str| {
        let mut dialog = crate::gui::astronomy_dialog::AstronomyDialog::new();
        dialog.open();
        let mut draw = || {
            capture(&ctx, Vec::new(), |ui| {
                assert!(dialog.show(ui.ctx(), grid, EN).is_none());
            })
        };
        draw();
        draw()
    };
    let asks = format!("⚠ {}", en(key::GEO_LOCATOR_NEEDED));
    let known = shown("JO81");
    assert!(!known.has_label(&asks));
    assert!(known.label_texts().iter().any(|text| text.contains('°')));
    let turn = known.names_with_role(Role::Button).len();
    for grid in ["", "JO", "52N 19E"] {
        let tree = shown(grid);
        assert!(tree.has_label(&asks), "{grid:?}");
        let texts = tree.label_texts().join("\n");
        assert!(!texts.contains('°'), "{grid:?}: {texts}");
        assert!(tree.names_with_role(Role::Button).len() < turn);
    }
}

/// `D-11-MED-02`: odznaki „nowy” idą za stanem, IOTA i gminą z formularza oraz za dziennikiem.
#[test]
fn v160_7b_the_award_status_follows_the_form_and_the_log() {
    let mut app = qso_form_test_app();
    assert!(app.settle_log(SETTLE));
    app.entry.callsign = "SP6ABC".into();
    app.entry.band = "20m".into();
    app.on_callsign_changed();
    app.refresh_slot_status();
    let new = |app: &SpLogApp| {
        let status = app.entry.active_award_status.as_ref().unwrap();
        (status.is_new_iota, status.is_new_pga)
    };
    assert_eq!(new(&app), (false, false));
    // Referencja w trakcie pisania jeszcze nic nie znaczy.
    for (iota, pga, expected) in [
        ("EU-", "WR", (false, false)),
        ("EU-00", "WR0", (false, false)),
        ("EU-001", "WR01", (true, true)),
        ("", "WR01", (false, true)),
    ] {
        app.entry.iota = iota.into();
        app.entry.pga = pga.into();
        app.refresh_slot_status();
        assert_eq!(new(&app), expected, "{iota:?} {pga:?}");
    }

    // Zapisane QSO zmienia odpowiedź bez ponownego wpisywania znaku.
    let worked = |app: &SpLogApp| app.entry.active_award_status.as_ref().unwrap().is_worked_b4;
    assert!(!worked(&app));
    let mut qso = station("SP6ABC", "20m", 269);
    qso.mode.clone_from(&app.entry.mode);
    qso.journal_id = Some(app.active_journal.id.clone());
    app.services.ingestor.ingest(qso, QsoOrigin::Form).unwrap();
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));
    app.refresh_slot_status();
    assert!(worked(&app));

    // Dopóki dyplomy się wczytują, program nie twierdzi, że coś jest nowe.
    app.log.pending_steps |= steps::AWARDS;
    app.refresh_slot_status();
    assert!(app.entry.active_award_status.is_none());
    app.log.pending_steps &= !steps::AWARDS;
    app.refresh_slot_status();
    assert!(worked(&app));
}

/// `D-11-MED-03`: drugi eksport PDF albo GPX nie rusza, dopóki pierwszy trzyma w pamięci
/// dziennik.
#[test]
fn v160_7b_one_log_export_runs_at_a_time() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    let first = app.begin_log_export();
    assert!(first.is_some());
    assert!(app.begin_log_export().is_none());
    // Przed pytaniem o plik: w teście okno wyboru nie miałoby na czym się pokazać.
    app.export_pdf_log();
    app.export_gpx_log();
    let said = last_toast(&app);
    assert_eq!(said.as_deref(), Some(en(key::EXPORT_STILL_RUNNING)));
    drop(first);
    assert!(app.begin_log_export().is_some());
}

/// `D-13-MED-01`: Mini HUD ma te same pasma i emisje co formularz.
#[test]
fn v160_7b_the_mini_hud_offers_every_band_and_mode() {
    use crate::gui::qso_entry::{STANDARD_BANDS, STANDARD_MODES};
    fn hud(app: &mut SpLogApp, ui: &mut egui::Ui) {
        crate::gui::mini_hud::render_mini_hud_bar(app, ui);
    }
    let lists = [
        (key::QSO_BAND, &STANDARD_BANDS[..]),
        (key::QSO_MODE, &STANDARD_MODES[..]),
    ];
    for (name, expected) in lists {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = EN;
        app.config.compact_hud_mode = true;
        app.entry.band = "23cm".into();
        app.entry.mode = "PSK31".into();
        let ctx = egui::Context::default();
        click(&ctx, &mut app, en(name), hud);
        frame(&ctx, &mut app, Vec::new(), hud);
        let (tree, _) = frame(&ctx, &mut app, Vec::new(), hud);
        let offered = tree.names_with_role(Role::Button);
        for item in expected {
            assert!(offered.iter().any(|o| o == item), "{item}: {offered:?}");
        }
    }
}

fn wizard(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::welcome_wizard::render_welcome_wizard(app, ui.ctx());
}

/// Zmiany na wszystkich zakładkach kreatora.
fn change_everything(app: &mut SpLogApp) {
    let config = &mut app.config;
    config.station.callsign = "SP9NEW".into();
    config.station.gridsquare = "KO02".into();
    config.cat_host = "10.0.0.7".into();
    config.cat_port = 4599;
    config.lotw_username = "other".into();
    config.lotw_password = "other".into();
    config.qrz_api_key = "other".into();
    config.clublog_email = "other@example.com".into();
    config.clublog_api_key = "other".into();
    config.quick_access.show_cw = !config.quick_access.show_cw;
    app.runtime.rest_api_enabled = true;
    app.runtime.rest_api_port = 18_080;
    app.digital.js8call_enabled = true;
    app.gui.appearance.language = Language::De;
    app.gui.appearance.theme_preset = crate::gui::theme::ThemePreset::ALL[2];
}

/// `G-13-MED-03`: „Anuluj”, `Esc` i zamknięcie z zewnątrz cofają wszystko, co zmienił kreator.
#[tokio::test]
async fn v160_7b_cancel_in_the_wizard_undoes_every_change() {
    let cancel: fn(&egui::Context, &mut SpLogApp) =
        |ctx, app| click(ctx, app, tr(key::BTN_CANCEL, Language::De), wizard);
    let escape: fn(&egui::Context, &mut SpLogApp) = |ctx, app| {
        let keys = s17g_key_tap(egui::Key::Escape, egui::Modifiers::NONE);
        frame(ctx, app, keys, wizard);
    };
    let outside: fn(&egui::Context, &mut SpLogApp) = |ctx, app| {
        app.gui.chrome.show_welcome_wizard = false;
        frame(ctx, app, Vec::new(), wizard);
    };
    for (way, close) in [("cancel", cancel), ("esc", escape), ("outside", outside)] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = EN;
        app.config.station.callsign = "SP6INA".into();
        app.save_station_config();
        let print = |app: &SpLogApp| {
            let mut config = app.snapshot_config();
            config.rest_api_key.clear();
            (
                serde_json::to_value(&config).unwrap(),
                app.runtime.rest_api_port,
            )
        };
        let before = print(&app);
        let secrets = |app: &SpLogApp| {
            let config = &app.config;
            let [a, b, c] = [
                &config.lotw_password,
                &config.qrz_api_key,
                &config.clublog_api_key,
            ];
            [a.clone(), b.clone(), c.clone()]
        };
        let secret_before = secrets(&app);
        let ctx = egui::Context::default();
        app.gui.chrome.show_welcome_wizard = true;
        frame(&ctx, &mut app, Vec::new(), wizard);
        let typed = app.config.station.callsign.clone();
        crate::gui::welcome_wizard::edit(&mut app, change_everything);
        assert_eq!(app.config.station.callsign, typed, "only the copy changes");
        close(&ctx, &mut app);
        assert!(!app.gui.chrome.show_welcome_wizard, "{way}");
        assert_eq!(print(&app), before, "{way}");
        assert_eq!(secrets(&app), secret_before, "{way}");
        assert!(app.runtime.rest_api_server.is_none(), "{way}");
        assert!(app.digital.js8call_listener.is_none(), "{way}");
    }
}

/// Dziennik przełączony w trakcie pracy kreatora zachowuje swój znak po „Anuluj”.
#[test]
fn v160_7b_cancel_in_the_wizard_keeps_the_station_of_another_journal() {
    let mut app = qso_form_test_app();
    app.config.station.callsign = "SP6INA".into();
    app.gui.chrome.show_welcome_wizard = true;
    let ctx = egui::Context::default();
    frame(&ctx, &mut app, Vec::new(), wizard);
    app.active_journal.id = "CLUB".into();
    app.config.station.callsign = "SP6KLB".into();
    let keys = s17g_key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    frame(&ctx, &mut app, keys, wizard);
    assert_eq!(app.config.station.callsign, "SP6KLB");
}

/// „Zapisz i uruchom” włącza i wyłącza usługi od razu, a dane stacji trafiają też do profilu
/// (`D-13-MED-05`).
#[tokio::test]
async fn v160_7b_saving_the_wizard_starts_and_stops_services() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    let profile = app.config.station.clone();
    app.config.active_profile_id.clone_from(&profile.id);
    app.config.station_profiles = vec![profile];
    // Wolne porty: REST na czymś, czego nikt nie zajmuje, JS8Call bez programu.
    let free = || {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap().port()
    };
    app.digital.js8call_host = "127.0.0.1".into();
    app.digital.js8call_port = free();
    let ctx = egui::Context::default();
    for enabled in [true, false] {
        app.gui.chrome.show_welcome_wizard = true;
        frame(&ctx, &mut app, Vec::new(), wizard);
        crate::gui::welcome_wizard::edit(&mut app, |app| {
            app.config.station.callsign = "SP6INA".into();
            app.runtime.rest_api_enabled = enabled;
            app.runtime.rest_api_port = free();
            app.digital.js8call_enabled = enabled;
        });
        click(&ctx, &mut app, en(key::WIZARD_SAVE_AND_START), wizard);
        assert!(!app.gui.chrome.show_welcome_wizard);
        assert_eq!(app.config.station.callsign, "SP6INA", "kept");
        assert_eq!(app.runtime.rest_api_server.is_some(), enabled);
        assert_eq!(app.digital.js8call_listener.is_some(), enabled);
    }
    assert_eq!(app.config.station_profiles[0].callsign, "SP6INA");
}

/// `D-13-MED-05`: „Zapisz profil stacji” zmienia aktywny profil, więc dane przetrwają
/// przełączenie na inny i powrót. Zwykły zapis ustawień profilu nie rusza.
#[test]
fn v160_7b_saving_the_station_profile_changes_the_profile() {
    fn ledger(app: &mut SpLogApp, ui: &mut egui::Ui) {
        crate::gui::station_ledger::render_station_ledger_body(app, ui);
    }
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    let profile = |id: &str, call: &str| crate::core::station::StationProfile {
        id: id.into(),
        name: format!("Profile {id}"),
        callsign: call.into(),
        ..Default::default()
    };
    app.config.station_profiles = vec![profile("home", "SP6INA"), profile("field", "SP6INA/P")];
    app.activate_station_profile("home");
    app.config.station.gridsquare = "JO80".into();
    app.config.station.name = "other".into();
    app.save_station_config();
    assert_eq!(app.config.station_profiles[0].gridsquare, "");

    let ctx = egui::Context::default();
    click(&ctx, &mut app, en(key::LEDGER_SAVE_PROFILE), ledger);
    let stored = &app.config.station_profiles[0];
    assert_eq!(
        (stored.id.as_str(), stored.name.as_str()),
        ("home", "Profile home")
    );
    app.activate_station_profile("field");
    assert_eq!(app.config.station.gridsquare, "");
    app.activate_station_profile("home");
    assert_eq!(app.config.station.gridsquare, "JO80");
}

/// `D-14-MED-02`, `D-14-MED-03`: nagranie przerwane samo przestaje być pokazywane, a komunikat
/// mówi, gdzie jest jego część.
#[test]
fn v160_7b_an_interrupted_recording_is_reported_and_forgotten() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    app.voice_keyer.recording = Some(1);
    let lost = AudioRecorderError::Ended { kept: None };
    app.recording_ended(RecordingOwner::Qso, &lost);
    assert_eq!(app.voice_keyer.recording, Some(1), "another recording");
    let said = last_toast(&app);
    assert_eq!(said.as_deref(), Some(en(key::RECORDING_ENDED)));
    let kept = AudioRecorderError::Ended {
        kept: Some("/tmp/part.wav".into()),
    };
    app.recording_ended(RecordingOwner::VoiceKeyer, &kept);
    assert_eq!(app.voice_keyer.recording, None);
    let text = Msg::new(key::RECORDING_ENDED_KEPT).arg("path", "/tmp/part.wav");
    let said = last_toast(&app);
    assert_eq!(said, Some(text.text(EN)));

    // Drugi slot nie przejmuje nagrania pierwszego.
    app.voice_keyer.recording = Some(0);
    crate::gui::voice_keyer::toggle_recording(&mut app, 1);
    assert_eq!(app.voice_keyer.recording, Some(0));
    let said = last_toast(&app);
    assert_eq!(said.as_deref(), Some(en(key::RECORDING_BUSY_KEYER)));
}

/// `RG-4-MED-01`: otwarty kreator nie zmienia ustawień stacji przed „Zapisz”.
#[test]
fn v160_7c_the_wizard_changes_nothing_before_save() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    app.config.station.callsign = "SP0OLD".to_string();
    app.gui.chrome.show_welcome_wizard = true;
    let ctx = egui::Context::default();
    let wizard = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::welcome_wizard::render_welcome_wizard(app, ui.ctx());
    };
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), wizard);
    assert_ne!(tree.label_texts().len(), 0);
    assert_eq!(app.config.station.callsign, "SP0OLD");
    crate::gui::welcome_wizard::edit(&mut app, |app| {
        app.config.station.callsign = "SP0NEW".to_string();
    });
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), wizard);
    assert_ne!(tree.label_texts().len(), 0);
    assert_eq!(app.config.station.callsign, "SP0OLD", "not saved yet");
}

/// Usunięcie ustawień operatora pyta i czeka (`G-13-LOW-01`, `D-12-LOW-04`, `G-12-LOW-04`,
/// `D-13-LOW-07`). `Esc` zostawia wszystko, a zmiana listy w tym czasie niczego innego nie usuwa.
#[test]
fn v160_7c_removals_ask_first() {
    use crate::gui::removal::Removal;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    let page = |name: &str| crate::core::station::WorkspacePage {
        name: name.to_string(),
        layout: crate::gui::workspace_profiles::capture_profile(&qso_form_test_app(), name),
    };
    app.config.workspace_pages = vec![page("One"), page("Two"), page("Three"), page("Four")];
    let names = |app: &SpLogApp| -> Vec<String> {
        app.config
            .workspace_pages
            .iter()
            .map(|p| p.name.clone())
            .collect()
    };
    app.ask_page_removal(1);
    assert_eq!(names(&app).len(), 4, "only a question");
    assert!(app.any_modal_open());
    let ctx = egui::Context::default();
    let question = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::removal::render_removal_question(app, ui.ctx());
    };
    let (tree, _) = frame(&ctx, &mut app, Vec::new(), question);
    assert!(
        tree.label_texts().join(" ").contains("Two"),
        "{:?}",
        tree.label_texts()
    );
    app.close_top_modal();
    assert_eq!(names(&app).len(), 4);

    app.ask_page_removal(1);
    app.config.workspace_pages.remove(0);
    app.confirm_removal();
    assert_eq!(
        names(&app),
        ["Two", "Three", "Four"],
        "another page is there now"
    );
    app.ask_page_removal(0);
    app.confirm_removal();
    assert_eq!(names(&app), ["Three", "Four"]);

    // Ostatni profil stacji zostaje.
    let only = app.config.station_profiles.first().map(|p| p.id.clone());
    if let (Some(id), 1) = (only, app.config.station_profiles.len()) {
        app.ask_removal(Removal::StationProfile(id), "x");
        app.confirm_removal();
        assert_eq!(app.config.station_profiles.len(), 1);
    }
}

/// `D-12-LOW-16`: niezapisane zmiany w klubach nie znikają bez pytania.
#[test]
fn v160_7c_unsaved_clubs_are_not_lost_without_a_question() {
    use crate::gui::clubs_editor::ClubsEditorAction;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = EN;
    let row = crate::core::clubs::ClubRow {
        callsign: "SP0TST".to_string(),
        code: "ONE".to_string(),
        name: String::new(),
        number: None,
        color: (1, 2, 3),
    };
    app.gui.dialogs.clubs_editor.open_with(vec![row]);
    app.gui.dialogs.clubs_shown = true;
    app.gui.dialogs.clubs_editor.edit_for_test();
    app.gui.dialogs.clubs_editor.is_open = false;
    app.answer_clubs_editor(ClubsEditorAction::None);
    assert!(app.gui.dialogs.clubs_editor.is_open, "the window stays");
    assert!(app.gui.dialogs.removal.is_some());
    app.close_top_modal();
    assert_eq!(app.gui.dialogs.clubs_editor.rows().len(), 1);
    app.close_top_modal();
    assert!(app.gui.dialogs.removal.is_some(), "Esc asks as well");
    app.confirm_removal();
    assert!(!app.gui.dialogs.clubs_editor.is_open);
    app.answer_clubs_editor(ClubsEditorAction::None);
    assert!(app.gui.dialogs.removal.is_none(), "no second question");
}

/// `RD-4-LOW-01`: druga prośba w trakcie szukania nie uruchamia drugiego zapytania, tylko
/// powtarza szukanie po zakończeniu pierwszego.
#[test]
fn v160_7c_one_search_for_duplicates_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, _) = with_duplicates(dir.path(), &ctx);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.duplicates.search = Some(receiver);
    click(&ctx, &mut app, en(key::DUPLICATES_SCAN_BTN), duplicates);
    // Odpowiedź pierwszego szukania jest już nieaktualna: okno pokazuje wynik następnego.
    sender
        .send(Ok(Vec::new()))
        .expect("the first search is still awaited");
    frame(&ctx, &mut app, Vec::new(), duplicates);
    wait_for_duplicates(&ctx, &mut app);
    assert_eq!(app.duplicates.groups.len(), 1);
}
