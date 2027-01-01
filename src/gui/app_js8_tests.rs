// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno JS8Call w aplikacji (`v1.6.0` #4, `4A` commit 7): jedno kliknięcie to jedno polecenie,
//! a nic poza kliknięciem nie nadaje.

use super::call_queue::hold_enter;
use super::callers::{NOON, en, station};
use super::map::texts;
use super::*;
use crate::cluster::aggregator::SpotSource;
use crate::core::i18n::key;
use crate::digital::js8_action::Outcome;
use crate::digital::js8_inbox::{Directed, Heard, MAX_MESSAGES};
use crate::digital::js8_link::{Delivery, Js8Event, Js8Link};
use crate::digital::js8_protocol::Js8Config;
use crate::gui::js8_panel::render_js8_body;
use crate::gui::state::Tile;
use std::time::Instant;

struct Js8 {
    station: super::callers::Station,
    link: Js8Link,
}

/// Program połączony z nowszym JS8Call, ze zgodą na nadawanie.
fn connected() -> Js8 {
    let mut station = station();
    let app = &mut station.app;
    let link = app.new_js8_link();
    app.digital.js8call_enabled = true;
    app.digital.js8call_state.connected = true;
    app.digital.js8call_state.version = Some("3.0.1".to_string());
    app.config.js8.send = true;
    let mut js8 = Js8 { station, link };
    js8.event(Js8Event::Config(Js8Config {
        can_heartbeat: Some(true),
        ..Js8Config::default()
    }));
    js8
}

impl Js8 {
    fn app(&mut self) -> &mut SpLogApp {
        &mut self.station.app
    }

    fn event(&mut self, event: Js8Event) {
        self.app().js8_event(event, NOON, Instant::now());
    }

    /// Linie, które wyszłyby do JS8Call na tym komputerze.
    fn lines(&self) -> Vec<String> {
        let mut written = Vec::new();
        assert!(self.link.write_orders(&mut written, true, || 1));
        let written = String::from_utf8(written).unwrap();
        written.lines().map(str::to_string).collect()
    }

    fn transmit_lines(&self) -> Vec<String> {
        let mut lines = self.lines();
        lines.retain(|line| line.contains("SEND_MESSAGE") || line.contains("SEND_HB"));
        lines
    }

    fn toasts(&mut self) -> usize {
        std::mem::take(&mut self.app().gui.chrome.toasts).len()
    }
}

fn message(from: &str, to: &str) -> Directed {
    Directed {
        from: from.to_string(),
        to: to.to_string(),
        command: "SNR?".to_string(),
        text: String::new(),
        complete: true,
        cut: false,
        snr: Some(-7),
        grid: Some("PM95".to_string()),
        freq_hz: 14_079_500,
        at: NOON,
    }
}

fn heard(call: &str) -> Heard {
    Heard {
        call: call.to_string(),
        grid: Some("PM95".to_string()),
        snr: Some(-7),
        freq_hz: 14_079_500,
        at: NOON,
    }
}

fn hello() -> String {
    "K1ABC TNX 73".to_string()
}

/// Setki wiadomości i stacji z włączonym wszystkim, co program robi sam: ani jednego polecenia.
#[test]
fn v160_4a_js8call_never_transmits_by_itself() {
    let mut js8 = connected();
    let settings = &mut js8.app().config.js8;
    (settings.alert, settings.spots) = (true, true);
    for n in 0..400 {
        let call = format!("JA{}X{}", n % 10, n);
        js8.event(Js8Event::Heard(heard(&call)));
        js8.event(Js8Event::Directed(message(&call, "SP6INA")));
        js8.event(Js8Event::Transmits(n % 2 == 0));
        if n % 50 == 0 {
            js8.event(Js8Event::Disconnected);
            js8.event(Js8Event::Connected);
        }
        js8.app().poll_js8_window(Instant::now());
    }
    assert_eq!(js8.app().digital.js8.inbox.items().len(), MAX_MESSAGES);
    assert_eq!(js8.lines(), [] as [String; 0]);
}

/// Klaster, „Gdzie teraz zawołać?”, mapa, reguła alertu, wtyczka i QSO z REST API przy otwartych
/// drogach do obu programów: setki dekodów, spotów i klatek, a na końcu klik strojenia.
#[tokio::test]
async fn v160_4a_the_other_routes_never_make_a_program_transmit() {
    let mut js8 = connected();
    let app = js8.app();
    super::spot_alerts::only_rule(app, crate::core::spot_alert::AlertConditions::default());
    app.config.callers.alerts = true;
    app.config.cluster_spots.wsjtx_cq_spots = true;
    app.config.world_map.squares = crate::core::station::SquareLayer::Heard;
    app.cluster.connected = true;
    assert!(app.settle_needed(SETTLE));
    let ctx = egui::Context::default();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        super::callers::window(app, ui);
        egui::Panel::left("a").show(ui, |ui| {
            crate::gui::operator_assistant::render_operator_assistant_body(app, ui);
        });
        egui::Panel::right("b").show(ui, |ui| {
            crate::gui::cluster_panel::render_cluster_body(app, ui);
        });
        super::map::map_view(app, ui);
    };
    for step in 0..120_u32 {
        let call = format!("JA{}X{step}", step % 10);
        js8.station.clock.advance(6);
        let app = js8.app();
        let cq = format!("CQ {call} PM95");
        super::callers::hear(app, "WSJT-X", 14_074_000, &[&cq, "SP6INA K1ABC -05"]);
        let mut spot = s9_spot(&call, 14_074.0, "FT8 -10 dB");
        spot.spotter = "SP7VV".to_string();
        spot.received_at = app.feeds.clock.now().unix;
        app.ingest_spot(spot);
        if step % 10 == 0 {
            let script = r#"set_qso_field("comment", "x"); notify("x"); send_cw("CQ");
                send_voice("CQ"); play_sound("x");"#;
            app.services.plugin_engine.eval(script).unwrap();
            app.process_plugin_commands();
            // Tak kończy się zapis QSO przez REST API.
            app.reload_qsos();
            assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
        }
        app.poll_js8_window(Instant::now());
        s17g_frame(&ctx, app, Vec::new(), &mut view);
    }
    let app = js8.app();
    let shown = (app.cluster.advice.list.len(), app.cluster.spots.len());
    assert!(shown.0 > 0 && shown.1 > 50, "{shown:?}");
    // Samo okno asystenta: nad resztą leży okno WSJT-X.
    let mut assistant = crate::gui::operator_assistant::render_operator_assistant_body;
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, app, &mut assistant);
    s17g_click_text(&ctx, app, en(key::ADVICE_GO), 0, &mut assistant);
    assert_ne!(app.entry.callsign, "", "the click filled the form");
    let sent = s8_sent(&mut js8.station.rx);
    let kinds: std::collections::BTreeSet<Option<u32>> =
        sent.iter().map(WsjtxOutgoing::packet_type).collect();
    assert!(!kinds.contains(&Some(4)), "Reply: {kinds:?}");
    assert_eq!(js8.lines(), [] as [String; 0]);
}

#[test]
fn v160_4a_sending_needs_consent_and_filling_does_not() {
    let mut js8 = connected();
    js8.app().config.js8.send = false;
    js8.app().send_js8(hello());
    js8.app().heartbeat_js8();
    // Dwie odmowy z tego samego powodu to jeden komunikat.
    assert_eq!((js8.lines().len(), js8.toasts()), (0, 1));
    js8.app().fill_js8(hello());
    let lines = js8.lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("TX.SET_TEXT") && lines[0].contains(&hello()));

    js8.app().config.js8.send = true;
    js8.app().send_js8(hello());
    js8.app().heartbeat_js8();
    let lines = js8.lines();
    assert_eq!(lines.len(), 2, "one click, one command: {lines:?}");
    assert!(lines[0].contains("TX.SEND_MESSAGE") && lines[0].contains(&hello()));
    assert!(lines[1].contains("STATION.SEND_HB"));
}

/// Gdy nadaje SPLogbook albo JS8Call, wiadomość nie wychodzi. Zatrzymać wolno zawsze.
#[test]
fn v160_4a_js8call_messages_wait_for_nobody() {
    let mut js8 = connected();
    js8.event(Js8Event::Transmits(true));
    js8.app().send_js8(hello());
    js8.app().heartbeat_js8();
    assert_eq!((js8.lines().len(), js8.toasts()), (0, 1));
    js8.app().config.js8.send = false;
    js8.app().halt_js8();
    assert!(js8.lines()[0].contains("RIG.TX_HALT"), "always allowed");
    // Nic, co odrzucono, nie wychodzi później samo.
    js8.app().config.js8.send = true;
    js8.event(Js8Event::Transmits(false));
    js8.app().poll_js8_window(Instant::now());
    assert_eq!(js8.lines(), [] as [String; 0]);

    // Starsza wersja: bez polecenia, z tekstem, co zrobić.
    js8.app().digital.js8call_state.version = None;
    js8.app().digital.js8.config = None;
    js8.app().halt_js8();
    js8.app().heartbeat_js8();
    assert_eq!((js8.lines().len(), js8.toasts()), (0, 2));

    js8.app().digital.js8call_state.connected = false;
    js8.app().send_js8(hello());
    assert_eq!(js8.lines(), [] as [String; 0]);
}

/// Przytrzymany Enter na „Wyślij” i „Wyślij heartbeat” to jedno polecenie.
#[test]
fn v160_4a_a_held_key_sends_one_js8_message() {
    for name in [key::JS8_SEND, key::JS8_HEARTBEAT] {
        let mut js8 = connected();
        js8.app().digital.js8.to = "K1ABC".to_string();
        js8.app().digital.js8.body = "tnx 73".to_string();
        let ctx = egui::Context::default();
        let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| render_js8_body(app, ui);
        hold_enter(&ctx, js8.app(), &mut view, en(name));
        assert_eq!(js8.transmit_lines().len(), 1, "{}", en(name));
    }
}

#[test]
fn v160_4a_messages_to_me_are_counted_and_announced() {
    let mut js8 = connected();
    js8.app().config.js8.groups = vec!["SPNET".to_string()];
    js8.event(Js8Event::Directed(message("K1ABC", "SP6INA")));
    assert_eq!(js8.toasts(), 0, "the alert is off by default");
    js8.app().config.js8.alert = true;
    for to in ["SP6INA/P", "@SPNET", "@ALLCALL", "DL1XX"] {
        js8.event(Js8Event::Directed(message("K1ABC", to)));
    }
    assert_eq!(js8.toasts(), 1, "only the message to me");
    assert_eq!(js8.app().digital.js8.inbox.unread(), 2);
    assert!(js8.app().tile_title(Tile::Js8Call.id()).ends_with("(2)"));

    // Okno pokazuje wiadomości i stacje z krajem, a obejrzane nie są już nowe.
    js8.event(Js8Event::Heard(heard("JA1XX")));
    js8.app().open_tile(Tile::Js8Call);
    js8.app().poll_js8_window(Instant::now());
    let ctx = egui::Context::default();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| render_js8_body(app, ui);
    let mut shown = Vec::new();
    for _ in 0..3 {
        shown = texts(&s17g_frame(&ctx, js8.app(), Vec::new(), &mut view));
    }
    for text in ["K1ABC", "@SPNET", "PM95", "Japan", "14.0795 MHz", "-7 dB"] {
        assert!(shown.iter().any(|shown| shown == text), "{text}: {shown:?}");
    }
    assert!(shown.iter().any(|shown| shown.starts_with("JA1XX")));
    assert_eq!(js8.app().digital.js8.inbox.unread(), 0);
    assert_eq!(js8.lines(), [] as [String; 0]);
}

/// Podgląd to dokładnie to, co wyjdzie, a znaki spoza alfabetu widać przed wysłaniem.
#[test]
fn v160_4a_the_preview_is_the_sent_text() {
    let mut js8 = connected();
    js8.app().digital.js8.to = "k1abc".to_string();
    js8.app().digital.js8.body = "tnx  73".to_string();
    let ctx = egui::Context::default();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| render_js8_body(app, ui);
    let mut shown = |js8: &mut Js8| {
        s17g_frame(&ctx, js8.app(), Vec::new(), &mut view);
        texts(&s17g_frame(&ctx, js8.app(), Vec::new(), &mut view)).join("\n")
    };
    assert!(shown(&mut js8).contains("Exact text: K1ABC TNX 73"));
    js8.app().digital.js8.body = "tnx #1".to_string();
    let text = shown(&mut js8);
    assert!(
        text.contains("cannot transmit these characters: #"),
        "{text}"
    );
    assert!(!text.contains("Exact text"), "{text}");
}

#[test]
fn v160_4a_a_broken_connection_never_says_sent() {
    let mut js8 = connected();
    js8.app().send_js8(hello());
    assert_eq!(js8.transmit_lines().len(), 1);
    js8.app().poll_js8_window(Instant::now());
    js8.event(Js8Event::Disconnected);
    js8.event(Js8Event::Connected);
    js8.app().poll_js8_window(Instant::now());
    let action = js8.app().digital.js8.action.clone().unwrap();
    assert_eq!(action.outcome, Outcome::Unknown);
    assert_eq!(js8.lines(), [] as [String; 0], "no retry");
}

/// Stacje trafiają na listę spotów tylko po włączeniu, z częstotliwością z wiadomości.
#[test]
fn v160_4a_js8call_stations_become_spots_when_switched_on() {
    let mut js8 = connected();
    js8.event(Js8Event::Heard(heard("JA1XX")));
    assert_eq!(js8.app().cluster.spots.len(), 0);
    js8.app().config.js8.spots = true;
    js8.event(Js8Event::Heard(heard("JA1XX")));
    js8.event(Js8Event::Heard(heard("SP6INA")));
    let spots: Vec<_> = js8.app().cluster.spots.iter().cloned().collect();
    assert_eq!(spots.len(), 1, "never the own station");
    assert_eq!(spots[0].origin.source, SpotSource::Js8Call);
    assert!(spots[0].is_skimmer && (spots[0].frequency_khz - 14_079.5).abs() < 0.001);
    js8.app().config.js8.spots = false;
    js8.app().apply_cluster_spot_settings(NOON);
    assert_eq!(js8.app().cluster.spots.len(), 0);
}

#[test]
fn v160_4a_the_js8call_window_is_named_for_screen_readers() {
    let mut js8 = connected();
    js8.event(Js8Event::Directed(message("K1ABC", "SP6INA")));
    js8.event(Js8Event::Heard(heard("JA1XX")));
    js8.app().config.js8.templates = vec!["TNX QSO 73".to_string()];
    let ctx = egui::Context::default();
    let tree = v150_settle(&ctx, js8.app(), render_js8_body);
    assert_eq!(tree.unnamed_controls(), [] as [String; 0]);
}

fn js8_toasts(app: &SpLogApp) -> Vec<String> {
    let toasts = app.gui.chrome.toasts.iter();
    toasts.map(|toast| toast.message.clone()).collect()
}

/// „STOP nadawania” zatrzymuje też JS8Call, a nieudane zatrzymanie widać bez okna JS8Call.
#[tokio::test]
async fn v160_7a_stop_tx_halts_js8call() {
    let mut js8 = connected();
    js8.event(Js8Event::Transmits(true));
    let source = crate::gui::ptt_input::PttActionSource::ScreenButton;
    js8.app().stop_transmission(source);
    let lines = js8.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("RIG.TX_HALT"));
    js8.toasts();
    js8.app().poll_js8_window(Instant::now());
    let later = Instant::now() + std::time::Duration::from_secs(30);
    js8.app().js8_event(Js8Event::Transmits(true), NOON, later);
    for _ in 0..3 {
        js8.app().poll_js8_window(later);
    }
    assert_eq!(js8_toasts(js8.app()), [en(key::JS8_STILL_TRANSMITS)]);
}

/// Starsze JS8Call nie zna polecenia: okno każe zatrzymać je ręcznie i nie mówi o sukcesie.
#[tokio::test]
async fn v160_7a_stop_tx_never_reports_success_with_an_older_js8call() {
    for version in [Some("3.0.1".to_string()), None] {
        let by_hand = version.is_none();
        let mut js8 = connected();
        let (runtime, _rigs) = crate::cat::test_support::scripted_station(&["rig-a"]).await;
        js8.app().cat.runtime = runtime;
        js8.app().digital.js8call_state.version = version;
        let source = crate::gui::ptt_input::PttActionSource::ScreenButton;
        js8.app().stop_transmission(source);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        js8.app().poll_stop_watch(Instant::now());
        js8.app().poll_background_notices();
        let shown = js8_toasts(js8.app());
        assert!(
            !shown.iter().any(|text| text == en(key::TX_STOP_DONE)),
            "{shown:?}"
        );
        // Sukces dopiero po potwierdzeniu z JS8Call.
        if !by_hand {
            let number = js8.app().digital.js8.action.as_ref().unwrap().number;
            js8.event(Js8Event::Delivery(number, Delivery::Passed));
            js8.app().poll_stop_watch(Instant::now());
            assert!(
                js8.app().cat.stop_watch.is_some(),
                "JS8Call has not answered"
            );
            js8.event(Js8Event::Transmits(false));
            js8.app().poll_stop_watch(Instant::now());
        }
        let shown = js8_toasts(js8.app());
        let has = |name| shown.iter().any(|text| text == en(name));
        assert_eq!(has(key::JS8_HALT_BY_HAND), by_hand, "{shown:?}");
        assert_eq!(has(key::TX_STOP_DONE), !by_hand, "{shown:?}");
    }
}

/// JS8Call nadaje: program to wie wszędzie, także przy zmianie profilu i alertach.
#[test]
fn v160_7a_a_transmitting_js8call_means_the_station_transmits() {
    let mut js8 = connected();
    js8.event(Js8Event::Transmits(false));
    assert!(!js8.app().is_transmitting() && !js8.app().may_be_transmitting());
    js8.event(Js8Event::Transmits(true));
    assert!(js8.app().is_transmitting() && js8.app().may_be_transmitting());
    assert!(js8.app().alert_moment(NOON).transmitting);
    js8.event(Js8Event::Disconnected);
    js8.app().digital.js8call_state.connected = false;
    assert!(!js8.app().is_transmitting() && !js8.app().may_be_transmitting());
}
