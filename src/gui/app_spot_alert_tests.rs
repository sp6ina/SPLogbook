// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy alertów spotów (`v1.6.0` #1, `1D`): jedno źródło oceny dla alertu, odznaki i znaków
//! WSJT-X oraz rozdzielone przełączniki dźwięków.

use super::spot_status::{SPOTS, status_app, unloaded_app};
use super::*;
use crate::cloud::updater::DatabaseUpdater;
use crate::cluster::telnet::{ClusterEvent, DxSpot};
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Language, key, tr};
use crate::core::lotw_users::LotwListError;
use crate::core::spot_alert::{
    AlertAction, AlertConditions, AlertEngine, AlertRule, AlertSound, Continent, LotwCondition,
    SpotAlertSettings,
};
use crate::core::station::NotificationSettings;
use crate::gui::state::online_sync::SyncEffect;
use crate::gui::state::spot_alerts::AwaitingSpot;
use crate::gui::state::{SpotBadgeKind, ToastSeverity};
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

pub(super) fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Świeży spot innej stacji; `time_utc` to teraz.
pub(super) fn heard(call: &str, frequency_khz: f64, comment: &str) -> DxSpot {
    let mut spot = s9_spot(call, frequency_khz, comment);
    spot.spotter = "SP9XYZ".to_string();
    spot.time_utc = jiff::Timestamp::now().strftime("%H%M").to_string();
    spot
}

/// Spot z linii węzła.
fn line(text: &str) -> DxSpot {
    crate::cluster::telnet::parse_dx_spot(text).unwrap()
}

/// Kanał zdarzeń klastra bez sieci.
pub(super) fn node(app: &mut SpLogApp) -> Sender<ClusterEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    tx
}

pub(super) fn send(app: &mut SpLogApp, node: &Sender<ClusterEvent>, spots: &[DxSpot]) {
    for spot in spots {
        node.send(ClusterEvent::Spot(spot.clone())).unwrap();
    }
    app.poll_cluster_events();
}

/// Praca alertów w klatce aż do końca wczytywania list LoTW i eQSL AG w ich wątkach.
pub(super) fn settle_lotw(app: &mut SpLogApp) {
    let deadline = std::time::Instant::now() + SETTLE;
    app.poll_spot_alerts(now());
    while app.cluster.alerts.lotw.is_loading() || app.cluster.alerts.eqsl_ag.is_loading() {
        assert!(std::time::Instant::now() < deadline, "LoTW and AG lists");
        std::thread::sleep(std::time::Duration::from_millis(1));
        app.poll_spot_alerts(now());
    }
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
            // Bez pamięci powtórzeń i limitów z poprzednich spotów.
            app.cluster.alerts.engine = AlertEngine::default();
            let spot = heard(&call, khz, comment);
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

            let ft8 = app.cluster_spot_badge(&heard(&call, khz, "FT8"));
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
    let mut stale = heard("SP1OLD", 21_010.0, "CW");
    stale.received_at -= 11 * 60;
    let spots = [
        heard("JA1XX", 14_010.0, "CW"),
        heard("DL2XX", 21_010.0, "CW"),
        heard("SP3XX", 14_030.0, "CW"),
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
    send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
    app.cluster.spots.clear();
    let many: Vec<DxSpot> = (0..3000)
        .map(|n| heard(&format!("DL{n}A"), 14_000.0 + f64::from(n % 300), "CW"))
        .collect();
    send(&mut app, &node, &many);
    assert_eq!(app.cluster.alerts.awaiting.len(), 1000);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    for _ in 0..1000 / AwaitingSpot::PER_FRAME {
        app.poll_cluster_events();
    }
    assert_eq!(alerted(&mut app), Vec::<String>::new());
    assert!(app.cluster.alerts.awaiting.is_empty());
}

/// Po zmianie dziennika liczy się tylko nowy dziennik.
#[test]
fn v160_1d_after_a_journal_change_the_alert_uses_the_new_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    send(&mut app, &node, &[heard("DL7XX", 14_010.0, "CW")]);
    assert_eq!(alerted(&mut app), Vec::<String>::new());

    app.active_journal.id = "PORTABLE".to_string();
    app.rebuild_awards_full();
    app.poll_log_pipeline();
    send(&mut app, &node, &[heard("DL8XX", 14_020.0, "CW")]);
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "not loaded yet");
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), ["DL8XX"], "new in this journal");
}

pub(super) fn wsjtx_app(app: &mut SpLogApp) -> crate::digital::wsjtx_queue::CommandReceiver {
    app.poll_wsjtx();
    let (tx, rx) = crate::digital::wsjtx_queue::commands();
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
        space_weather: true,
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
        send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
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
/// spotach. Wszystkie przełączniki są w menu ustawień.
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
        let mut boxes = v150_settle(&ctx, &mut app, menu).names_with_role(Role::CheckBox);
        let mut names = [
            key::NOTIFY_SPOT_ALERTS,
            key::NOTIFY_QSO_SAVED_SOUND,
            key::NOTIFY_BAND_OPENING,
            key::NOTIFY_SPACE_WEATHER,
        ]
        .map(|name| tr(name, lang).to_string());
        boxes.sort();
        names.sort();
        assert_eq!(boxes, names, "{lang:?}");
        for name in &names {
            let _ = v150_click(&ctx, &mut app, menu, name);
        }
        let expected = NotificationSettings {
            space_weather: false,
            ..switches(true, false, false)
        };
        assert_eq!(app.config.notifications, expected);
        let saved = AppConfig::load_from_file(&app.paths.config_file_path).unwrap();
        assert_eq!(saved.notifications, expected);
    }
}

/// Wszystkie statusy z tabeli przykładów: alarmuje tylko nowy kraj.
#[test]
fn v160_1d_only_a_new_country_alerts_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let spots = SPOTS.map(|(call, khz, comment, _)| heard(call, khz, comment));
    send(&mut app, &node, &spots);
    assert_eq!(alerted(&mut app), ["JA1XX"]);
    let mut respot = spots[0].clone();
    respot.spotter = "SP1AAA".to_string();
    send(&mut app, &node, &[respot]);
    assert_eq!(alerted(&mut app), Vec::<String>::new(), "merged");
}

pub(super) fn toasts(app: &SpLogApp) -> Vec<String> {
    let toasts = app.gui.chrome.toasts.iter();
    toasts.map(|toast| toast.message.clone()).collect()
}

pub(super) fn history(app: &SpLogApp) -> Vec<(String, Vec<String>)> {
    let alerts = app.cluster.alerts.engine.history().iter();
    alerts
        .map(|alert| (alert.spot.dx_call.clone(), alert.rule_names.clone()))
        .collect()
}

/// Jedyna reguła aplikacji: nazwa `Mine`, dymek i dźwięk.
pub(super) fn only_rule(app: &mut SpLogApp, when: AlertConditions) {
    app.config.spot_alerts.rules = vec![
        AlertRule {
            id: 100,
            name: "Mine".to_string(),
            starter: None,
            enabled: true,
            when,
            action: AlertAction {
                sound: Some(AlertSound::Low),
                ..AlertAction::default()
            },
        }
        .into(),
    ];
}

pub(super) fn calls(patterns: &[&str]) -> AlertConditions {
    AlertConditions {
        calls: patterns.iter().map(|call| (*call).to_string()).collect(),
        ..AlertConditions::default()
    }
}

/// Partia, którą węzeł przysyła po połączeniu (`sh/dx` i stare linie), nie alarmuje; spoty na
/// żywo — tak, także gdy stację znała już historia.
#[test]
fn v160_1d_the_first_batch_after_connecting_is_silent() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    node.send(ClusterEvent::Connected {
        addr: "node:7300".to_string(),
        login: "SP6INA".to_string(),
    })
    .unwrap();
    let time = jiff::Timestamp::now().strftime("%H%M");
    let before = jiff::Timestamp::from_second(now() - 5 * 60)
        .unwrap()
        .strftime("%H%M");
    let batch = [
        line(&format!(
            " 14010.0  JA1XX       24-Dec-2026 {time}Z  CW              <SP9XYZ>"
        )),
        line(&format!(
            "DX de SP9XYZ:    14020.0  JA2XX        CW                    {before}Z"
        )),
    ];
    send(&mut app, &node, &batch);
    assert_eq!(app.cluster.spots.len(), 2, "still listed");
    assert_eq!(alerted(&mut app), Vec::<String>::new());
    let live = |call: &str, khz: &str| {
        line(&format!(
            "DX de SP8AAA:    {khz}  {call}        CW                    {time}Z"
        ))
    };
    send(
        &mut app,
        &node,
        &[live("JA1XX", "14010.0"), live("JA3XX", "14030.0")],
    );
    assert_eq!(alerted(&mut app), ["JA1XX", "JA3XX"]);
}

/// Zgłoszenie scalone z wpisem listy dopiero spełnia regułę: pierwszy człowiek, drugie
/// zgłoszenie, pierwszy skimmer z Europy.
#[test]
fn v160_1d_a_merged_report_can_complete_a_rule() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let time = jiff::Timestamp::now().strftime("%H%M");
    let skimmer = |by: &str, call: &str| {
        line(&format!(
            "DX de {by}-#:    14010.0  {call}        CW 25 dB 22 WPM CQ           {time}Z"
        ))
    };
    let human = AlertConditions {
        humans_only: true,
        ..calls(&["DL*"])
    };
    only_rule(&mut app, human);
    send(&mut app, &node, &[skimmer("K1TTT", "DL5XX")]);
    assert_eq!(history(&app).len(), 0);
    let mut person = heard("DL5XX", 14_010.0, "");
    send(&mut app, &node, &[person.clone()]);
    assert_eq!(history(&app).len(), 1);

    let two = AlertConditions {
        min_reports: Some(2),
        ..calls(&["DL*"])
    };
    only_rule(&mut app, two);
    app.cluster.alerts.engine.forget_repeats();
    person.dx_call = "DL6XX".to_string();
    send(&mut app, &node, &[person.clone(), person.clone()]);
    assert_eq!(history(&app).len(), 1, "the same reporter twice");
    person.spotter = "SP8AAA".to_string();
    send(&mut app, &node, &[person]);
    assert_eq!(history(&app).len(), 2);

    let near = AlertConditions {
        spotter_continents: vec![Continent::Eu],
        ..calls(&["DL*"])
    };
    only_rule(&mut app, near);
    app.cluster.alerts.engine.forget_repeats();
    send(&mut app, &node, &[skimmer("K1TTT", "DL7XX")]);
    assert_eq!(history(&app).len(), 2);
    send(&mut app, &node, &[skimmer("DL9GTB", "DL7XX")]);
    assert_eq!(history(&app).len(), 3);
}

/// QSO zapisane, zanim przyszedł spot albo wczytał się dziennik: stacja nie jest już nowa.
#[test]
fn v160_1d_a_qso_saved_before_the_alert_counts() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    store(&mut app, "JA9ZZ", "20m", "CW", 339);
    app.poll_log_pipeline();
    send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
    assert_eq!(alerted(&mut app), Vec::<String>::new());

    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    let node = super::spot_alerts::node(&mut app);
    send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
    store(&mut app, "JA9ZZ", "20m", "CW", 339);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(alerted(&mut app), Vec::<String>::new());
}

/// Własny spot i jego echo z klastra nie alarmują. „Ktoś mnie słyszy” mówi kto, gdzie i jak.
#[test]
fn v160_1d_the_own_call_rule_tells_who_hears_me() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    let node = node(&mut app);
    let own = AlertConditions {
        own_call: true,
        ..AlertConditions::default()
    };
    only_rule(&mut app, own);
    let mut echo = heard("SP6INA/P", 14_010.0, "CQ");
    echo.spotter = "SP6INA".to_string();
    send(&mut app, &node, &[echo, heard("DL5XX", 14_010.0, "CW")]);
    assert_eq!(toasts(&app), Vec::<String>::new());
    let time = jiff::Timestamp::now().strftime("%H%M");
    let skimmer = line(&format!(
        "DX de K1TTT-#:   14010.0  SP6INA/P     CW 23 dB 22 WPM CQ           {time}Z"
    ));
    send(&mut app, &node, &[skimmer]);
    assert_eq!(
        toasts(&app),
        ["K1TTT (NA), 23 dB hears you: SP6INA/P · 20m · 14010.0 kHz — Mine"]
    );
}

/// Zalew 1000 pasujących spotów: najwyżej trzy dymki naraz, ostrzeżenie zostaje, dźwięki w
/// limicie, wszystko w historii i jeden zbiorczy komunikat. Radio i formularz bez zmian.
#[test]
fn v160_1d_a_flood_leaves_room_for_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.cluster_spots.max_spots = 5000;
    let node = node(&mut app);
    only_rule(&mut app, calls(&["JA*"]));
    let _ = played::take();
    let warning = "disk almost full";
    app.gui
        .chrome
        .push_status_toast(ToastSeverity::Warning, warning);
    let before = (app.cat.rig_state.frequency_hz, app.entry.callsign.clone());
    let spots: Vec<DxSpot> = (0..1000)
        .map(|n| heard(&format!("JA{n}X"), 14_000.0 + f64::from(n % 300), "CW"))
        .collect();
    send(&mut app, &node, &spots);
    let shown = toasts(&app);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert_eq!(shown[0], warning);
    assert_eq!(played::take(), vec![Chime::Duplicate; 4]);
    assert_eq!(history(&app).len(), 200);
    assert_eq!(app.cluster.alerts.engine.unread(), 200);
    let after = (app.cat.rig_state.frequency_hz, app.entry.callsign.clone());
    assert_eq!(
        after, before,
        "an alert never touches the radio or the form"
    );

    // Zbiorczy komunikat czeka na miejsce i pojawia się raz.
    app.poll_spot_alerts(now() + 40);
    assert_eq!(toasts(&app).len(), 4);
    app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
    app.poll_spot_alerts(now() + 40);
    app.poll_spot_alerts(now() + 80);
    let more = "More alerts: 997. All of them are in the alert history.";
    assert_eq!(toasts(&app), [more]);
}

/// Podczas nadawania alert nie gra, a po nim nic nie jest odtwarzane; dymek jest zawsze.
#[tokio::test]
async fn v160_1d_no_sound_while_transmitting() {
    type Change = fn(&mut SpLogApp, bool);
    let causes: [(&str, Change); 5] = [
        ("radio", |app, on| {
            app.cat.connected = on;
            app.cat.ptt_active = on;
        }),
        ("rig state", |app, on| {
            app.cat.connected = on;
            app.cat.rig_state.ptt = on;
        }),
        ("cw", |app, on| {
            let buffer = &mut app.gui.dialogs.cw_terminal_dialog.buffer;
            buffer.abort();
            if on {
                buffer.append_to_queue("CQ TEST");
            }
        }),
        ("wsjtx", |app, on| {
            let mut status = s8_status("WSJT-X", 14_074_000);
            let WsjtxMessage::Status(state) = &mut status else {
                panic!("not a status")
            };
            state.transmitting = on;
            s8_feed(app, vec![status]);
        }),
        ("stale wsjtx", |app, on| {
            let mut status = s8_status("WSJT-X", 14_074_000);
            if let WsjtxMessage::Status(state) = &mut status {
                state.transmitting = true;
            }
            s8_feed(app, vec![status]);
            // Program zniknął bez pożegnania ponad minutę temu.
            let ago = std::time::Duration::from_secs(if on { 1 } else { 61 });
            app.digital.wsjtx.last_message = std::time::Instant::now().checked_sub(ago);
        }),
    ];
    for (cause, change) in causes {
        let dir = tempfile::tempdir().unwrap();
        let mut app = status_app(dir.path());
        let node = node(&mut app);
        only_rule(&mut app, calls(&["JA*"]));
        let _ = played::take();
        change(&mut app, true);
        app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
        send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
        assert_eq!(played::take(), [], "{cause}");
        assert_eq!(toasts(&app).len(), 1, "{cause}");
        change(&mut app, false);
        app.poll_cluster_events();
        assert_eq!(
            played::take(),
            [],
            "{cause}: a skipped sound is not played later"
        );
        send(&mut app, &node, &[heard("JA2XX", 14_020.0, "CW")]);
        assert_eq!(played::take(), [Chime::Duplicate], "{cause}");
    }

    // Klucz głosowy z PTT.
    let dir = tempfile::tempdir().unwrap();
    let app = status_app(dir.path());
    let task = app.voice_keyer.tx.begin(true);
    assert!(app.alert_moment(now()).transmitting);
    drop(task);
    assert!(!app.alert_moment(now()).transmitting);
}

/// Reguła z mnożnikiem działa tylko w trwającej sesji.
#[test]
fn v160_1d_a_multiplier_rule_ends_with_the_contest() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.cq_zone = 15;
    let node = node(&mut app);
    let mult = AlertConditions {
        contest: vec![ContestNeed::DoubleMult, ContestNeed::Mult],
        ..AlertConditions::default()
    };
    only_rule(&mut app, mult);
    send(&mut app, &node, &[heard("DL5XX", 14_010.0, "CW")]);
    assert_eq!(history(&app).len(), 0, "no session");
    app.contest.name = "CQ World Wide DX Contest (CW)".to_string();
    app.start_contest_session();
    app.poll_log_pipeline();
    send(&mut app, &node, &[heard("DL6XX", 14_020.0, "CW")]);
    assert!(app.settle_needed(SETTLE));
    app.poll_cluster_events();
    assert_eq!(history(&app).len(), 1, "waited for the session");
    let shown = toasts(&app);
    let alert = shown.iter().find(|toast| toast.ends_with("— Mine"));
    assert!(alert.unwrap().starts_with("⚑⚑"), "{shown:?}");
    app.end_contest_session();
    app.poll_log_pipeline();
    send(&mut app, &node, &[heard("DL7XX", 14_030.0, "CW")]);
    assert_eq!(history(&app).len(), 1, "the contest is over");
}

/// Dekod WSJT-X alarmuje tylko w regule, która wybrała to źródło.
#[tokio::test]
async fn v160_1d_wsjtx_decodes_need_their_own_rule() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let _rx = wsjtx_app(&mut app);
    app.config.cluster_spots.wsjtx_cq_spots = true;
    let decode = |app: &mut SpLogApp, message: &str| {
        let mut decode = s8_decode("WSJT-X", message);
        decode.time_ms = (now().rem_euclid(86_400) * 1000) as u32;
        let decode = WsjtxMessage::Decode(decode);
        s8_feed(app, vec![s8_status("WSJT-X", 14_074_000), decode]);
    };
    decode(&mut app, "CQ JA1XX PM95");
    assert_eq!(app.cluster.spots.len(), 1);
    assert_eq!(history(&app).len(), 0);
    let selected = AlertConditions {
        sources: vec![crate::cluster::aggregator::SpotSource::Wsjtx],
        ..calls(&["JA*"])
    };
    only_rule(&mut app, selected);
    decode(&mut app, "CQ JA2XX PM95");
    assert_eq!(
        history(&app),
        [("JA2XX".to_string(), vec!["Mine".to_string()])]
    );
}

/// Lista LoTW: bez pliku warunek jest niespełniony; plik czyta wątek w tle; zły plik nie
/// zastępuje dobrych danych ani na dysku, ani w pamięci; nowy plik wchodzi po pobraniu.
#[test]
fn v160_1d_the_lotw_list_is_loaded_and_replaced_safely() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let path = app.database_dir().join("lotw-user-activity.csv");
    let on_lotw = AlertConditions {
        lotw: Some(LotwCondition {
            max_days: 30,
            base_call: false,
        }),
        ..calls(&["DL*"])
    };
    only_rule(&mut app, on_lotw);
    settle_lotw(&mut app);
    assert_eq!(
        app.cluster.alerts.lotw.error(),
        Some(&LotwListError::Missing)
    );
    send(&mut app, &node, &[heard("DL5XX", 14_010.0, "CW")]);
    assert_eq!(history(&app).len(), 0);

    let day = |ago: i64| {
        let at = jiff::Timestamp::from_second(now() - ago * 86_400).unwrap();
        at.strftime("%Y-%m-%d,%H:%M:%S").to_string()
    };
    let list = format!("DL6XX,{}\nDL7XX,{}\n", day(3), day(300));
    DatabaseUpdater::store_lotw_users(&path, list.as_bytes()).unwrap();
    app.online
        .sync_effect_tx
        .send(SyncEffect::ReloadLotwUsers)
        .unwrap();
    app.poll_online_sync_logs();
    settle_lotw(&mut app);
    assert_eq!(app.cluster.alerts.lotw.error(), None);
    assert!(app.cluster.alerts.lotw.file_time().is_some());
    let spots = ["DL5XX", "DL6XX", "DL6XX/P", "DL7XX"].map(|call| heard(call, 14_020.0, "CW"));
    app.cluster.spots.clear();
    send(&mut app, &node, &spots);
    assert_eq!(
        history(&app),
        [("DL6XX".to_string(), vec!["Mine".to_string()])]
    );

    let refused = DatabaseUpdater::store_lotw_users(&path, b"<html>error 503</html>\n");
    assert!(refused.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), list);
    std::fs::write(&path, "damaged\nfile\n").unwrap();
    app.cluster.alerts.lotw.reload();
    settle_lotw(&mut app);
    assert_eq!(
        app.cluster.alerts.lotw.error(),
        Some(&LotwListError::NotAList)
    );
    assert!(app.cluster.alerts.lotw.find("DL6XX").is_some(), "kept");
    DatabaseUpdater::store_lotw_users(&path, format!("DL5XX,{}\n", day(1)).as_bytes()).unwrap();
    app.cluster.alerts.lotw.reload();
    settle_lotw(&mut app);
    assert!(app.cluster.alerts.lotw.find("DL5XX").is_some());
    assert!(app.cluster.alerts.lotw.find("DL6XX").is_none(), "replaced");
}

/// Reguły są zapisywane w konfiguracji; plik sprzed zmiany daje zestaw startowy, a reguła z
/// przyszłości nie psuje reszty ustawień i wraca do pliku bez zmian.
#[test]
fn v160_1d_the_rules_are_saved_with_the_settings() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value.as_object_mut().unwrap().remove("spot_alerts");
    let old: AppConfig = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(old.spot_alerts, SpotAlertSettings::default());

    let future = serde_json::json!({"id": 7, "name": "X", "enabled": true, "aurora": 5});
    value["spot_alerts"] = serde_json::json!({ "rules": [future], "muted": true });
    let mut loaded: AppConfig = serde_json::from_value(value).unwrap();
    assert!(loaded.spot_alerts.muted);
    assert_eq!(loaded.spot_alerts.active().count(), 0);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station_config.json");
    loaded.save_to_file(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["spot_alerts"]["rules"][0], future);
}

/// Hak `on_spot_alert` dostaje znak, częstotliwość, pasmo, emisję, status i nazwy reguł.
#[test]
fn v160_1d_the_plugin_hook_gets_the_alert() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("alert.rhai"),
        r#"fn on_spot_alert(dx_call, freq_khz, band, mode, status, rules) {
            notify(dx_call + " " + freq_khz + " " + band + " " + mode + " " + status + " " + rules);
        }"#,
    )
    .unwrap();
    let logs = tempfile::tempdir().unwrap();
    let mut app = status_app(logs.path());
    app.config.plugins_enabled = true;
    let timeout = std::time::Duration::from_secs(10);
    let host = &app.services.plugin_engine;
    host.set_enabled(true);
    host.load_dir(dir.path());
    assert!(host.wait_idle(timeout));
    let node = node(&mut app);
    send(&mut app, &node, &[heard("JA1XX", 14_010.5, "CW")]);
    assert!(app.services.plugin_engine.wait_idle(timeout));
    app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
    app.process_plugin_commands();
    assert_eq!(
        toasts(&app),
        [r#"JA1XX 14010.5 20m CW new_dxcc ["New country (ATNO)"]"#]
    );
}

/// `C-LOW-02`: spoty, które czekały na dziennik, przepadają po wyłączeniu alertów.
#[test]
fn v160_1d1_c_low_02_waiting_spots_end_with_the_alerts() {
    for on_again in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = unloaded_app(dir.path());
        let node = node(&mut app);
        send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
        assert_eq!(app.cluster.alerts.awaiting.len(), 1);
        app.config.notifications.spot_alerts = false;
        app.poll_cluster_events();
        app.config.notifications.spot_alerts = on_again;
        assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
        app.poll_cluster_events();
        assert_eq!(history(&app).len(), 0, "on again: {on_again}");
        // Następny spot alarmuje już normalnie.
        send(&mut app, &node, &[heard("JA2XX", 14_020.0, "CW")]);
        assert_eq!(history(&app).len(), usize::from(on_again));
    }
}

/// `C-LOW-02`: spot czeka na QSO właściwej sesji zawodów także wtedy, gdy ich wczytywanie się
/// jeszcze nie zaczęło albo wczytana jest poprzednia sesja.
#[test]
fn v160_1d1_c_low_02_an_alert_waits_for_its_own_contest_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.cq_zone = 15;
    let node = node(&mut app);
    let mult = AlertConditions {
        contest: vec![ContestNeed::DoubleMult, ContestNeed::Mult],
        ..AlertConditions::default()
    };
    only_rule(&mut app, mult);
    let contests = ["CQ World Wide DX Contest (CW)", "SP DX Contest"];
    for (n, contest) in contests.into_iter().enumerate() {
        app.contest.name = contest.to_string();
        app.start_contest_session();
        let spot = heard(&format!("DL{}XX", n + 5), 14_010.0 + n as f64, "CW");
        send(&mut app, &node, &[spot]);
        assert_eq!(history(&app).len(), n, "{contest}: not loaded yet");
        assert!(app.settle_needed(SETTLE));
        app.poll_cluster_events();
        assert_eq!(history(&app).len(), n + 1, "{contest}");
        app.end_contest_session();
    }
}

/// `C-LOW-02`: sesja, której nie da się wczytać albo której statusy są wyłączone, nie wstrzymuje
/// alertów.
#[test]
fn v160_1d1_c_low_02_a_session_that_never_loads_does_not_stop_the_alerts() {
    for unreadable in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = status_app(dir.path());
        let node = node(&mut app);
        app.contest.name = "CQ World Wide DX Contest (CW)".to_string();
        app.start_contest_session();
        if unreadable {
            app.services
                .log_db
                .lock()
                .unwrap()
                .execute_batch_for_test("ALTER TABLE qso_records RENAME TO qso_unreadable;")
                .unwrap();
        } else {
            app.config.cluster_spots.contest_status = false;
        }
        send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
        let deadline = std::time::Instant::now() + SETTLE;
        while history(&app).is_empty() && std::time::Instant::now() < deadline {
            app.poll_log_pipeline();
            app.poll_cluster_events();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(history(&app).len(), 1, "unreadable: {unreadable}");
        assert!(app.contest_spots().is_none());
    }
}

/// `C-LOW-04`: własny znak bez sufiksów pracy; sam sufiks nie jest znakiem.
#[test]
fn v160_1d1_c_low_04_the_own_call_is_known_without_its_suffixes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let mut wrong = Vec::new();
    for (own, mine, foreign) in [
        (
            "W1A/QRP",
            &["W1A", "W1A/P", "W1A/QRP", "HB9/W1A"][..],
            &["K1ABC/QRP", "W1AB", "QRP"][..],
        ),
        (
            "w1a/lgt",
            &["W1A", "W1A/LGT"],
            &["K1ABC/LGT", "K1ABC/LGT/P"],
        ),
        ("HB9/W1A/QRP", &["W1A", "HB9/W1A"], &["HB9/K1ABC", "HB9AA"]),
        (
            "HB9/SP6INA/P",
            &["SP6INA", "SP6INA/M", "DL/SP6INA"],
            &["HB9/SP6ABC/P", "K1ABC/P"],
        ),
        ("SP6INA/M", &["SP6INA", "SP6INA/P"], &["K1ABC/M"]),
        ("SP6INA", &["SP6INA/QRP"], &["K1ABC/QRP", "SP6IN"]),
    ] {
        app.config.station.callsign = own.to_string();
        for (call, expected) in mine
            .iter()
            .map(|call| (call, true))
            .chain(foreign.iter().map(|call| (call, false)))
        {
            let spot = heard(call, 14_010.0, "CW");
            let report = app.spot_report(&spot);
            let rating = app.spot_rating(&spot);
            let facts = app.alert_facts(&spot, rating, Some(&report), now(), |_| true);
            if facts.own_call != expected {
                wrong.push(format!("{own}: {call} is {}", facts.own_call));
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}
