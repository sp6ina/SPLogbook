// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy alertów spotów (`v1.6.0` #1, `1D`): jedno źródło oceny dla alertu, odznaki i znaków
//! WSJT-X oraz rozdzielone przełączniki dźwięków.

use super::spot_status::{SPOTS, status_app, unloaded_app};
use super::*;
use crate::cluster::telnet::{ClusterEvent, DxSpot};
use crate::core::i18n::{Language, key, tr};
use crate::core::station::NotificationSettings;
use crate::gui::state::SpotBadgeKind;
use crate::media::sounds::{Chime, played};
use std::sync::mpsc::Sender;

/// Losowe liczby ze stałym ziarnem.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }

    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.below(from.len())]
    }
}

/// Kanał zdarzeń klastra bez sieci.
fn node(app: &mut SpLogApp) -> Sender<ClusterEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    tx
}

fn send(app: &mut SpLogApp, node: &Sender<ClusterEvent>, spots: &[DxSpot]) {
    for spot in spots {
        node.send(ClusterEvent::Spot(spot.clone())).unwrap();
    }
    app.poll_cluster_events();
}

/// Znaki z komunikatów alertów od poprzedniego wywołania; każdy alert ma też dźwięk.
fn alerted(app: &mut SpLogApp) -> Vec<String> {
    let toasts = std::mem::take(&mut app.gui.chrome.toasts);
    let calls: Vec<String> = toasts
        .iter()
        .filter(|toast| toast.message.contains('⭐'))
        .filter_map(|toast| {
            let words = toast.message.split_whitespace();
            words
                .map(|word| word.trim_end_matches([',', '·', ':']))
                .find(|word| {
                    word.len() > 3
                        && word.chars().any(|c| c.is_ascii_digit())
                        && word
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
                .map(str::to_string)
        })
        .collect();
    let sounds = played::take();
    assert_eq!(sounds.is_empty(), calls.is_empty(), "{sounds:?} {calls:?}");
    calls
}

fn store(app: &mut SpLogApp, call: &str, band: &str, mode: &str, dxcc: u32) {
    let mut q = QsoRecord::new(call, band, mode);
    q.qso_date = "20260102".to_string();
    q.time_on = "120000".to_string();
    q.dxcc = Some(dxcc);
    q.journal_id = Some(app.active_journal.id.clone());
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&q))
        .unwrap();
}

/// Losowe dzienniki, ustawienia oceny i spoty (także spoza pasm i bez emisji): alert ATNO jest
/// dokładnie wtedy, gdy odznaka spotu to „nowy kraj”, a znak WSJT-X zgadza się z odznaką spotu
/// tej samej stacji.
#[tokio::test]
async fn v160_1d_the_alert_and_the_wsjtx_mark_always_agree_with_the_badge() {
    let mut random = Lcg(20_261_224);
    let (mut new, mut old, mut marks) = (0, 0, std::collections::HashSet::new());
    for round in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let mut app = status_app(dir.path());
        let node = node(&mut app);
        let mut logged = std::collections::HashSet::new();
        for _ in 0..random.below(12) {
            let (prefix, dxcc) = [("SP", 269), ("DL", 230), ("K", 291), ("JA", 339)]
                [random.below([1, 2, 3, 4][round % 4])];
            let call = format!("{prefix}{}AA", random.below(4));
            let band = random.pick(&["20m", "40m", "15m"]);
            let mode = random.pick(&["CW", "SSB", "FT8"]);
            if logged.insert((call.clone(), band, mode)) {
                store(&mut app, &call, band, mode, dxcc);
            }
        }
        assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
        let need = &mut app.config.cluster_spots.need;
        need.show_new_band = random.below(4) > 0;
        need.show_worked = random.below(4) > 0;
        need.show_unconfirmed = random.below(4) > 0;
        for n in 0..40 {
            let prefix = random.pick(&["SP", "DL", "K", "JA", "QQ"]);
            let call = format!("{prefix}{}AA", random.below(4));
            let khz = [14_010.0, 7_010.0, 21_250.0, 14_074.0, 13_900.0, 5_355.0][random.below(6)];
            let khz = khz + f64::from(n) * 0.1;
            let comment = random.pick(&["", "CW", "FT8", "SSB up 5"]);
            app.cluster.spots.clear();
            let spot = s9_spot(&call, khz, comment);
            send(&mut app, &node, std::slice::from_ref(&spot));
            let badge = app.cluster_spot_badge(&app.cluster.spots[0].clone());
            let expected: Vec<String> = (badge == SpotBadgeKind::NewDxcc)
                .then(|| call.clone())
                .into_iter()
                .collect();
            assert_eq!(alerted(&mut app), expected, "{round}/{n} {call} {khz}");
            if expected.is_empty() {
                old += 1;
            } else {
                new += 1;
            }

            let ft8 = app.cluster_spot_badge(&s9_spot(&call, khz, "FT8"));
            let mark = app.wsjtx_mark(&call, &spot.band, "FT8");
            let expected = match ft8 {
                SpotBadgeKind::NewDxcc => WsjtxMark::NewDxcc,
                SpotBadgeKind::NewBand => WsjtxMark::NewBand,
                SpotBadgeKind::NewMode => WsjtxMark::NewMode,
                SpotBadgeKind::NewSlot => WsjtxMark::NewSlot,
                SpotBadgeKind::Worked => WsjtxMark::WorkedBefore,
                SpotBadgeKind::Unconfirmed => WsjtxMark::Unconfirmed,
                SpotBadgeKind::Standard => WsjtxMark::Other,
            };
            assert_eq!(mark, expected, "{round}/{n} {call} {khz}");
            marks.insert(format!("{mark:?}"));
        }
    }
    assert!(new > 20 && old > 100, "{new} new, {old} old");
    assert!(marks.len() >= 6, "{marks:?}");
}

/// Spot sprzed wczytania dziennika czeka na nie: alarmuje tylko nowy kraj, który jest nadal
/// świeży, jest na liście i nie został w tym czasie zrobiony.
#[test]
fn v160_1d_a_spot_before_the_log_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    store(&mut app, "SP9ZZ", "20m", "CW", 269);
    let node = node(&mut app);
    let mut stale = s9_spot("SP1OLD", 21_010.0, "CW");
    stale.received_at -= 11 * 60;
    let spots = [
        s9_spot("JA1XX", 14_010.0, "CW"),
        s9_spot("DL2XX", 21_010.0, "CW"),
        s9_spot("SP3XX", 14_030.0, "CW"),
        stale,
    ];
    send(&mut app, &node, &spots);
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "nothing is known");
    app.poll_cluster_events();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), ["JA1XX"]);
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "only once");
}

/// Spot usunięty z listy przed wczytaniem dziennika nie alarmuje, a kolejka jest ograniczona.
#[test]
fn v160_1d_waiting_spots_are_bounded_and_must_still_be_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    let node = node(&mut app);
    app.config.cluster_spots.max_spots = 5000;
    send(&mut app, &node, &[s9_spot("JA1XX", 14_010.0, "CW")]);
    app.cluster.spots.clear();
    let many: Vec<DxSpot> = (0..3000)
        .map(|n| s9_spot(&format!("DL{n}A"), 14_000.0 + f64::from(n % 300), "CW"))
        .collect();
    send(&mut app, &node, &many);
    assert_eq!(app.cluster.alerts.awaiting.len(), 1000);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), Vec::<String>::new());
    assert!(app.cluster.alerts.awaiting.is_empty());
}

/// Po zmianie dziennika liczy się tylko nowy dziennik.
#[test]
fn v160_1d_after_a_journal_change_the_alert_uses_the_new_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    send(&mut app, &node, &[s9_spot("DL7XX", 14_010.0, "CW")]);
    assert_eq!(alerted(&mut app), Vec::<String>::new());

    app.active_journal.id = "PORTABLE".to_string();
    app.rebuild_awards_full();
    app.poll_log_pipeline();
    send(&mut app, &node, &[s9_spot("DL8XX", 14_020.0, "CW")]);
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "not loaded yet");
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), ["DL8XX"], "new in this journal");
}

fn wsjtx_app(app: &mut SpLogApp) -> tokio::sync::mpsc::UnboundedReceiver<WsjtxOutgoing> {
    app.poll_wsjtx();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    app.digital.wsjtx.out = Some(tx);
    rx
}

fn first_mark(app: &SpLogApp) -> WsjtxMark {
    app.digital.wsjtx.decodes[0].mark
}

/// Znaki WSJT-X są nieznane do wczytania dziennika i zmieniają się razem z nim: po wczytaniu,
/// zapisie QSO i zmianie dziennika.
#[tokio::test]
async fn v160_1d_wsjtx_marks_follow_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    let mut rx = wsjtx_app(&mut app);
    let cq = WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ JA1XX PM95"));
    s8_feed(&mut app, vec![s8_status("WSJT-X", 14_074_000), cq]);
    assert_eq!(first_mark(&app), WsjtxMark::Other, "the log is not loaded");
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());

    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(first_mark(&app), WsjtxMark::NewDxcc);
    let highlight = s8_highlight("WSJT-X", "JA1XX", WsjtxMark::NewDxcc);
    assert_eq!(s8_sent(&mut rx), [highlight]);

    store(&mut app, "JA1XX", "20m", "FT8", 339);
    assert!(app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(first_mark(&app), WsjtxMark::WorkedBefore);

    app.active_journal.id = "PORTABLE".to_string();
    app.rebuild_awards_full();
    app.poll_log_pipeline();
    app.poll_wsjtx();
    assert_eq!(first_mark(&app), WsjtxMark::Other, "not loaded yet");
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(first_mark(&app), WsjtxMark::NewDxcc);
}

/// Częstotliwość spoza pasm: kraj i emisja są oceniane, ale nie ma fałszywego „nowego pasma”.
#[tokio::test]
async fn v160_1d_a_dial_outside_the_bands_is_not_a_new_band() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let _rx = wsjtx_app(&mut app);
    store(&mut app, "DL1AA", "20m", "FT8", 230);
    assert!(app.settle_needed(SETTLE));
    let mark = |app: &mut SpLogApp, message: &str| {
        let decode = WsjtxMessage::Decode(s8_decode("WSJT-X", message));
        s8_feed(app, vec![s8_status("WSJT-X", 13_900_000), decode]);
        first_mark(app)
    };
    let germany = mark(&mut app, "CQ DL9XX JO62");
    assert_eq!(germany, WsjtxMark::Unconfirmed, "worked, never a new band");
    assert_eq!(mark(&mut app, "CQ JA1XX PM95"), WsjtxMark::NewDxcc);
}

/// Nowa emisja, nowy slot i brak potwierdzenia są w oknie WSJT-X z symbolem i nazwą; wtyczki
/// dostają dla nich `other`, a Band Activity zostaje bez wyróżnienia.
#[tokio::test]
async fn v160_1d_the_wsjtx_window_shows_every_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let mut rx = wsjtx_app(&mut app);
    store(&mut app, "K1AA", "40m", "FT8", 291);
    assert!(app.settle_needed(SETTLE));
    let decode = |message: &str| WsjtxMessage::Decode(s8_decode("WSJT-X", message));
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            decode("CQ DL9XX JO62"),
            decode("CQ K2XX FN42"),
        ],
    );
    let marks: Vec<WsjtxMark> = app.digital.wsjtx.decodes.iter().map(|r| r.mark).collect();
    assert_eq!(marks, [WsjtxMark::NewSlot, WsjtxMark::NewMode]);
    store(&mut app, "K3AA", "20m", "FT8", 291);
    assert!(app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(first_mark(&app), WsjtxMark::Unconfirmed);
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
    for mark in [
        WsjtxMark::NewMode,
        WsjtxMark::NewSlot,
        WsjtxMark::Unconfirmed,
    ] {
        assert_eq!((mark.id(), mark.colors()), ("other", None));
    }
    let ids = [
        WsjtxMark::NewDxcc,
        WsjtxMark::NewBand,
        WsjtxMark::WorkedBefore,
    ];
    assert_eq!(ids.map(WsjtxMark::id), ["new_dxcc", "new_band", "worked"]);

    app.gui.appearance.language = Language::En;
    let ctx = egui::Context::default();
    let mut draw = |a: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::wsjtx_window::render_wsjtx_body(a, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let texts = v141_frame_texts(&s17g_frame(&ctx, &mut app, Vec::new(), &mut draw));
    for kind in [SpotBadgeKind::NewMode, SpotBadgeKind::Unconfirmed] {
        let shown = texts.contains(&kind.label(Language::En));
        assert!(shown, "{kind:?} in {texts}");
    }
}

fn switches(spot_alerts: bool, qso_saved_sound: bool, band_opening: bool) -> NotificationSettings {
    NotificationSettings {
        spot_alerts,
        qso_saved_sound,
        band_opening,
    }
}

/// Każdy z trzech przełączników wyłącza tylko swoje dźwięki i komunikaty.
#[test]
fn v160_1d_each_switch_controls_only_its_own_event() {
    let all = switches(true, true, true);
    for (settings, expected) in [
        (
            all,
            vec![Chime::NewDxcc, Chime::QsoSaved, Chime::BandOpened],
        ),
        (
            switches(false, true, true),
            vec![Chime::QsoSaved, Chime::BandOpened],
        ),
        (
            switches(true, false, true),
            vec![Chime::NewDxcc, Chime::BandOpened],
        ),
        (
            switches(true, true, false),
            vec![Chime::NewDxcc, Chime::QsoSaved],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = status_app(dir.path());
        let node = node(&mut app);
        app.config.notifications = settings;
        let _ = played::take();
        send(&mut app, &node, &[s9_spot("JA1XX", 14_010.0, "CW")]);
        app.entry.callsign = "DL1ZZ".to_string();
        app.entry.band = "20m".to_string();
        app.entry.mode = "CW".to_string();
        app.entry.rst_sent = "599".to_string();
        app.entry.rst_rcvd = "599".to_string();
        app.save_qso();
        app.announce_band_openings(&["10m"]);
        assert_eq!(played::take(), expected, "{settings:?}");
        let opened = app
            .gui
            .chrome
            .toasts
            .iter()
            .filter(|toast| toast.message.contains("10m"))
            .count();
        assert_eq!(opened, usize::from(settings.band_opening), "{settings:?}");
    }
}

/// Hak `on_band_opened` działa także przy wyłączonym powiadomieniu o otwarciu pasma.
#[test]
fn v160_1d_the_band_opening_hook_runs_without_the_sound() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("band.rhai"),
        r#"fn on_band_opened(band) { notify("open " + band); }"#,
    )
    .unwrap();
    let mut app = s2_app();
    app.config.plugins_enabled = true;
    app.config.notifications.band_opening = false;
    let timeout = std::time::Duration::from_secs(10);
    let host = &app.services.plugin_engine;
    host.set_enabled(true);
    host.load_dir(dir.path());
    assert!(host.wait_idle(timeout));
    app.announce_band_openings(&["10m", "12m"]);
    assert!(app.services.plugin_engine.wait_idle(timeout));
    app.process_plugin_commands();
    let toasts: Vec<&str> = app
        .gui
        .chrome
        .toasts
        .iter()
        .map(|toast| toast.message.as_str())
        .collect();
    assert_eq!(toasts, ["open 10m", "open 12m"]);
    assert_eq!(played::take(), []);
}

/// Przełączniki są zapisywane, a konfiguracja sprzed zmiany ma wszystkie włączone.
#[test]
fn v160_1d_the_switches_are_saved_and_on_by_default() {
    let old: AppConfig = {
        let mut value = serde_json::to_value(AppConfig::default()).unwrap();
        value.as_object_mut().unwrap().remove("notifications");
        serde_json::from_value(value).unwrap()
    };
    assert_eq!(old.notifications, switches(true, true, true));
    let partial: NotificationSettings = serde_json::from_str(r#"{"spot_alerts":false}"#).unwrap();
    assert_eq!(partial, switches(false, true, true));

    let (_dir, mut app) = s7_app();
    app.config.notifications = switches(true, false, false);
    app.save_station_config();
    let saved = AppConfig::load_from_file(&app.paths.config_file_path).unwrap();
    assert_eq!(saved.notifications, switches(true, false, false));
}

/// Dzwonek w panelu klastra zmienia i zapisuje tylko alerty spotów, a jego podpowiedź mówi o
/// spotach. Wszystkie trzy przełączniki są w menu ustawień.
#[test]
fn v160_1d_the_switches_have_their_place_in_the_interface() {
    use egui::accesskit::Role;
    for lang in Language::ALL {
        let (_dir, mut app) = s7_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let bell: V150View = crate::gui::cluster_panel::render_cluster_body;
        let on = format!("🔔 {}", tr(key::CLUSTER_ALERT_ON, lang));
        let _ = v150_click(&ctx, &mut app, bell, &on);
        assert_eq!(app.config.notifications, switches(false, true, true));
        let saved = AppConfig::load_from_file(&app.paths.config_file_path).unwrap();
        assert_eq!(saved.notifications, switches(false, true, true));
        let tooltip = tr(key::CLUSTER_ALERT_TOOLTIP, lang);
        assert!(!tooltip.contains('≥'), "no K index: {tooltip}");

        let menu: V150View = crate::gui::menu::settings::notification_switches;
        let ctx = egui::Context::default();
        let boxes = v150_settle(&ctx, &mut app, menu).names_with_role(Role::CheckBox);
        let names = [
            key::NOTIFY_SPOT_ALERTS,
            key::NOTIFY_QSO_SAVED_SOUND,
            key::NOTIFY_BAND_OPENING,
        ]
        .map(|name| tr(name, lang).to_string());
        assert_eq!(boxes, names, "{lang:?}");
        for name in &names {
            let _ = v150_click(&ctx, &mut app, menu, name);
        }
        assert_eq!(app.config.notifications, switches(true, false, false));
        let saved = AppConfig::load_from_file(&app.paths.config_file_path).unwrap();
        assert_eq!(saved.notifications, switches(true, false, false));
    }
}

/// Wszystkie statusy z tabeli przykładów: alarmuje tylko nowy kraj.
#[test]
fn v160_1d_only_a_new_country_alerts_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let spots = SPOTS.map(|(call, khz, comment, _)| s9_spot(call, khz, comment));
    send(&mut app, &node, &spots);
    assert_eq!(alerted(&mut app), ["JA1XX"]);
    let mut respot = spots[0].clone();
    respot.spotter = "SP1AAA".to_string();
    send(&mut app, &node, &[respot]);
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "merged");
}
