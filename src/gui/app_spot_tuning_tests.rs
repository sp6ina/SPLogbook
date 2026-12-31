// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Strojenie na spot (`v1.6.0` #1, `1C.2a`): lista klastra, panorama, skok do potrzebnej stacji,
//! mapa świata i okno zawodów ustawiają częstotliwość, emisję, split i referencje tak samo.
//! Radio to atrapa, która zapisuje polecenia.

use super::bandmap_status::{NEXT, bandmap_app, bandmap_view, press_jump};
use super::*;
use crate::cat::test_support::{CommandLog, counting_runtime};
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::telnet::DxSpot;
use crate::core::i18n::{Language, key, tr};
use crate::core::spot_alert::AlertEngine;
use crate::gui::state::spot_alerts::AlertTab;
use crate::gui::state::{ToastQueue, ToastSeverity};

/// Program z panoramą 20 m i radiem, które zapisuje polecenia.
async fn tuning_app(dir: &std::path::Path) -> (Box<SpLogApp>, CommandLog) {
    let mut app = bandmap_app(dir);
    let (runtime, _rig, log) = counting_runtime(true).await;
    app.cat.runtime = runtime;
    (app, log)
}

/// Polecenia wysłane do radia od ostatniego wywołania. Strojenie trzyma blokadę huba do końca
/// swojej sekwencji.
async fn sent(app: &SpLogApp, log: &CommandLog) -> Vec<String> {
    tokio::task::yield_now().await;
    drop(app.cat.runtime.hub().lock().await);
    std::mem::take(&mut *log.lock().unwrap())
}

/// Radio i formularz po łączności SSB ze splitem.
fn working_split_on_ssb(app: &mut SpLogApp) {
    app.cat.rig_state.frequency_hz = 14_250_000;
    app.cat.rig_state.mode = "USB".to_string();
    app.cat.rig_state.passband_hz = 2700;
    app.cat.rig_state.split_enabled = true;
    app.cat.vfo_split = true;
    app.entry.mode = "SSB".to_string();
    app.entry.callsign.clear();
    app.cluster.last_jump = None;
    app.gui.chrome.toasts = ToastQueue::default();
}

/// Po stacji `UP 5` skok do stacji bez splitu wyłącza split także w radiu: inaczej odbiór byłby
/// na nowej stacji, a nadawanie przy poprzedniej.
#[tokio::test]
async fn v160_a_jump_from_a_split_station_switches_the_split_off() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, log) = tuning_app(dir.path()).await;
    app.tune_to_cluster_spot(&s9_spot("DL9XX", 14_025.0, "CW UP 5"));
    assert!(app.cat.rig_state.split_enabled);
    assert!(
        sent(&app, &log)
            .await
            .contains(&"SetSplitFrequency(14030000)".to_string())
    );
    press_jump(&egui::Context::default(), &mut app, NEXT);
    assert_eq!(app.entry.callsign, "DL3XX");
    assert_eq!(
        (app.cat.rig_state.split_enabled, app.cat.vfo_split),
        (false, false)
    );
    let commands = sent(&app, &log).await;
    assert!(
        commands
            .iter()
            .any(|c| c.starts_with("SetSplit { enabled: false")),
        "{commands:?}"
    );
}

/// Skok z SSB na stację CW przestawia emisję radia i formularza, więc QSO ma właściwą emisję.
#[tokio::test]
async fn v160_a_jump_to_a_cw_station_sets_the_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, log) = tuning_app(dir.path()).await;
    working_split_on_ssb(&mut app);
    press_jump(&egui::Context::default(), &mut app, NEXT);
    assert_eq!(app.entry.callsign, "JA1XX");
    assert_eq!(app.draft_qso_from_entry().mode, "CW");
    assert_eq!(app.cat.rig_state.mode, "CW");
    let commands = sent(&app, &log).await;
    assert!(
        commands.contains(&"SetMode { mode: \"CW\", passband_hz: 500 }".to_string()),
        "{commands:?}"
    );
}

type TuneWay = (&'static str, fn(&egui::Context, &mut SpLogApp));

fn palette_command(app: &mut SpLogApp, label: crate::core::i18n::Key) {
    let mut commands = crate::gui::command_palette::COMMANDS.iter();
    let command = commands.find(|c| c.label_key == label).expect("command");
    (command.run)(app);
}

/// Każda droga do stacji `JA1XX`; pierwsza to lista klastra, wzorzec dla pozostałych.
const WAYS: [TuneWay; 9] = [
    ("cluster list", |ctx, app| {
        let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
            crate::gui::cluster_panel::render_cluster_body(app, ui);
        };
        s17g_warm_up(ctx, app, &mut draw);
        s17g_click_text(ctx, app, "JA1XX ⭐", 0, &mut draw);
    }),
    ("QSY button", |ctx, app| {
        let name = format!(
            "QSY JA1XX, {}",
            tr(key::CLUSTER_STATUS_NEW_DXCC, Language::En)
        );
        let _ = v150_click(ctx, app, bandmap_view, &name);
    }),
    ("next button", |ctx, app| {
        let name = tr(key::SHORTCUTS_NEXT_NEEDED_SPOT, Language::En);
        let _ = v150_click(ctx, app, bandmap_view, name);
    }),
    ("previous button", |ctx, app| {
        let name = tr(key::SHORTCUTS_PREVIOUS_NEEDED_SPOT, Language::En);
        let _ = v150_click(ctx, app, bandmap_view, name);
    }),
    ("Ctrl+J", |ctx, app| press_jump(ctx, app, NEXT)),
    ("Ctrl+Shift+J", |ctx, app| {
        press_jump(ctx, app, NEXT.plus(egui::Modifiers::SHIFT));
    }),
    ("palette, next", |_, app| {
        palette_command(app, key::SHORTCUTS_NEXT_NEEDED_SPOT);
    }),
    ("palette, previous", |_, app| {
        palette_command(app, key::SHORTCUTS_PREVIOUS_NEEDED_SPOT);
    }),
    ("alert history", |ctx, app| {
        let spot = app.cluster.spots[0].clone();
        app.cluster.alerts.engine = AlertEngine::default();
        let report = crate::core::spot_alert::Report {
            source: crate::cluster::aggregator::SpotSource::Telnet,
            time_utc: String::new(),
            ..app.spot_report(&spot)
        };
        app.alert_on_report(report, spot.received_at);
        app.cluster.alerts.window.tab = AlertTab::History;
        app.gui.chrome.toasts = ToastQueue::default();
        let name = format!("Tune to JA1XX, {:.1} kHz", spot.frequency_khz);
        let view: V150View = |app, ui| {
            crate::gui::spot_alert_window::render_spot_alerts_body(app, ui);
        };
        let _ = v150_click(ctx, app, view, &name);
    }),
];

/// Każda droga wysyła do radia te same polecenia i tak samo zmienia formularz, przy każdej
/// emisji, splicie i ustawieniach strojenia.
#[tokio::test]
async fn v160_every_way_to_a_spot_sends_the_same_commands() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, log) = tuning_app(dir.path()).await;
    let cw = "SetMode { mode: \"CW\", passband_hz: 500 }";
    let usb = "SetMode { mode: \"USB\", passband_hz: 2700 }";
    let off = "SetSplit { enabled: false, tx_vfo: \"VFOB\" }";
    let on = "SetSplit { enabled: true, tx_vfo: \"VFOB\" }";
    let up_5 = "SetSplitFrequency(14200000)";
    // (kHz, komentarz, ustawienia włączone, emisja w formularzu, split, polecenia po
    // częstotliwości, ostrzeżenie)
    #[rustfmt::skip]
    let cases: [(f64, &str, bool, &str, bool, &[&str], bool); 5] = [
        (14_010.0, "CW", true, "CW", false, &[cw], false),
        (14_195.0, "SSB UP 5", true, "SSB", true, &[usb, up_5, on], false),
        (14_030.0, "CW UP", true, "CW", false, &[cw], true),
        (14_074.0, "FT8", true, "FT8", false, &[], false),
        (14_010.0, "CW UP 5", false, "SSB", true, &[], false),
    ];
    for (khz, comment, settings, mode, split, after_frequency, warned) in cases {
        app.config.cluster_spots.tune_sets_mode = settings;
        app.config.cluster_spots.tune_sets_split = settings;
        app.cluster
            .spots
            .replace_all(vec![s9_spot("JA1XX", khz, comment)]);
        // Split gaśnie pierwszy, a wraca ostatni.
        let mut expected: Vec<String> = settings.then(|| off.to_string()).into_iter().collect();
        expected.push(format!("SetFrequency({})", (khz * 1000.0) as u64));
        expected.extend(after_frequency.iter().map(ToString::to_string));
        for (way, tune) in WAYS {
            let context = format!("{comment}, settings {settings}, {way}");
            working_split_on_ssb(&mut app);
            tune(&egui::Context::default(), &mut app);
            assert_eq!(app.entry.callsign, "JA1XX", "{context}");
            assert_eq!(sent(&app, &log).await, expected, "{context}");
            assert_eq!(app.entry.mode, mode, "{context}");
            assert_eq!(app.entry.band, "20m", "{context}");
            assert_eq!(app.cat.rig_state.split_enabled, split, "{context}");
            let message = tr(key::CLUSTER_SPLIT_UNSPECIFIED, Language::En);
            let mut toasts = app.gui.chrome.toasts.iter();
            let warning =
                toasts.any(|t| t.severity == ToastSeverity::Warning && t.message == message);
            assert_eq!(warning, warned, "{context}");
        }
    }
}

/// Klik w pustą skalę to strojenie ręczne: zmienia samą częstotliwość.
#[tokio::test]
async fn v160_a_click_on_the_band_map_scale_changes_only_the_frequency() {
    use crate::gui::bandmap::{BandmapAction, apply_bandmap_action};
    let dir = tempfile::tempdir().unwrap();
    let (mut app, log) = tuning_app(dir.path()).await;
    working_split_on_ssb(&mut app);
    apply_bandmap_action(&mut app, BandmapAction::Tune(14_010_000));
    assert_eq!(sent(&app, &log).await, ["SetFrequency(14010000)"]);
    assert_eq!(app.entry.mode, "SSB");
    assert!(app.cat.rig_state.split_enabled && app.cat.vfo_split);
}

/// Spot z współrzędnymi, żeby był też na mapie świata.
fn on_the_map(mut spot: DxSpot) -> DxSpot {
    spot.coords = Some([36.4, 138.4]);
    spot
}

fn click_on_the_world_map(app: &mut SpLogApp) {
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::world_map::render_world_map_content(app, ui);
    };
    s17g_warm_up(&ctx, app, &mut draw);
    let map = app.world_map.last_map_rect.expect("map");
    let pos = map.min
        + egui::vec2(
            (138.4 + 180.0) / 360.0 * map.width(),
            (90.0 - 36.4) / 180.0 * map.height(),
        );
    for event in [
        egui::Event::PointerMoved(pos),
        s17g_pointer(pos, true),
        s17g_pointer(pos, false),
    ] {
        s17g_frame(&ctx, app, vec![event], &mut draw);
    }
}

fn click_in_the_contest_window(app: &mut SpLogApp) {
    let ctx = egui::Context::default();
    let view: V150View = |app, ui| crate::gui::contest::render_contest_body(app, ui);
    let _ = v150_click(&ctx, app, view, tr(key::CONTEST_SPOT_LIST, Language::En));
    let _ = v150_click(
        &ctx,
        app,
        view,
        tr(key::CONTEST_SPOT_FILL_ENTRY, Language::En),
    );
}

/// Referencje POTA/SOTA korespondenta zawsze należą do klikniętej stacji: park poprzedniej nie
/// trafia do następnego QSO. Własne referencje zostają.
#[tokio::test]
async fn v160_every_view_replaces_the_references_of_the_previous_station() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _log) = tuning_app(dir.path()).await;
    app.entry.my_refs.pota = "PL-0100".to_string();
    let views: [(&str, fn(&mut SpLogApp)); 3] = [
        ("band map", |app| {
            press_jump(&egui::Context::default(), app, NEXT);
        }),
        ("world map", click_on_the_world_map),
        ("contest window", click_in_the_contest_window),
    ];
    let mut left = Vec::new();
    for (view, tune) in views {
        for (spot, pota, sota) in [
            (s9_spot("JA1XX", 14_010.0, "CW"), "", ""),
            (
                f08_award_spot("JA2XX", 14_012.0, AwardProgram::Pota, "JP-0002"),
                "JP-0002",
                "",
            ),
            (
                f08_award_spot("JA3XX", 14_014.0, AwardProgram::Sota, "JA/NN-001"),
                "",
                "JA/NN-001",
            ),
        ] {
            let call = spot.dx_call.clone();
            app.entry.pota = "US-0001".to_string();
            app.entry.sota = "W7O/CN-001".to_string();
            app.cluster.spots.replace_all(vec![on_the_map(spot)]);
            tune(&mut app);
            assert_eq!(app.entry.callsign, call, "{view}");
            if (app.entry.pota.as_str(), app.entry.sota.as_str()) != (pota, sota) {
                left.push(format!(
                    "{view}, {call}: {} {}",
                    app.entry.pota, app.entry.sota
                ));
            }
            assert_eq!(app.entry.my_refs.pota, "PL-0100", "{view}");
        }
    }
    assert_eq!(left, Vec::<String>::new());
}

/// `A-LOW-04`: do odczytu z radia program zna częstotliwość nadawania ze spotu (VFO B i znacznik
/// na panoramie), a po wyłączeniu splitu, każdą drogą, już jej nie pokazuje.
#[tokio::test]
async fn v160_1d1_a_low_04_the_local_state_knows_the_split_frequency() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _log) = tuning_app(dir.path()).await;
    let split = |app: &SpLogApp| {
        let state = &app.cat.rig_state;
        (
            state.split_enabled,
            app.cat.vfo_split,
            state.tx_frequency_hz,
        )
    };
    let on = s9_spot("DL9XX", 14_025.0, "CW UP 5");
    let next = s9_spot("DL9YY", 14_030.0, "CW");
    app.cat.rig_state.tx_frequency_hz = Some(7_000_000);
    app.tune_to_cluster_spot(&on);
    assert_eq!(split(&app), (true, true, Some(14_030_000)));
    app.tune_to_cluster_spot(&next);
    assert_eq!(split(&app), (false, false, None), "the next station");
    app.tune_to_cluster_spot(&on);
    app.set_vfo_split(false);
    assert_eq!(split(&app), (false, false, None), "the SPLIT button");
    // Bez zmiany splitu w ustawieniach stan zostaje.
    app.tune_to_cluster_spot(&on);
    app.config.cluster_spots.tune_sets_split = false;
    app.tune_to_cluster_spot(&next);
    assert_eq!(split(&app), (true, true, Some(14_030_000)), "kept");
}

/// `A-MED-03`: split poza pasmem stacji DX i odstęp po przecinku nie przestawiają nadawania.
#[tokio::test]
async fn v160_1d1_a_med_03_a_split_outside_the_band_is_never_set() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, log) = tuning_app(dir.path()).await;
    for (khz, comment, warned) in [
        (14_345.0, "SSB UP 10", true),
        (14_005.0, "CW DOWN 10", false),
        (14_025.0, "CW UP, 59", true),
        (13_900.0, "SSB UP 5", true),
        (13_900.0, "SSB QSX 13910", false),
    ] {
        app.gui.chrome.toasts = ToastQueue::default();
        app.tune_to_cluster_spot(&s9_spot("DL9XX", khz, comment));
        let commands = sent(&app, &log).await;
        let split = commands.iter().any(|c| {
            c.starts_with("SetSplitFrequency") || c.starts_with("SetSplit { enabled: true")
        });
        assert!(
            !split && !app.cat.rig_state.split_enabled,
            "{comment}: {commands:?}"
        );
        let message = tr(key::CLUSTER_SPLIT_UNSPECIFIED, Language::En);
        let mut toasts = app.gui.chrome.toasts.iter();
        assert_eq!(toasts.any(|t| t.message == message), warned, "{comment}");
    }
}
