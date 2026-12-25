// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Gdzie teraz zawołać?” w programie (`v1.6.0` #3, `3B`, K-1): wybór stacji, klik w to, co
//! widać, brak poleceń bez kliknięcia, koszt, puste listy, mapa i ustawienia.

use super::hearing::{psk, reports};
use super::map::{map_view, texts};
use super::spot_alerts::now;
use super::spot_status::{SPOTS, status_app, unloaded_app};
use super::*;
use crate::cat::test_support::counting_runtime;
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::rbn::RbnInfo;
use crate::cluster::telnet::DxSpot;
use crate::core::call_advice::{HeardHere, HeardThere, Part, SPOT_MINUTES};
use crate::core::contest_spot::ContestNeed;
use crate::core::feed::FeedClock;
use crate::core::feed::testing::ManualClock;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::station::{AppConfig, CallAdviceSettings};
use crate::gui::a11y::audit::capture as capture_tree;
use crate::gui::state::{Tile, ViewsState};

type Clock = std::sync::Arc<ManualClock>;

fn view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::operator_assistant::render_operator_assistant_body(app, ui);
}

fn prepare(app: &mut SpLogApp) -> Clock {
    let clock = ManualClock::at(now());
    app.feeds.clock = clock.clone();
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    app.cluster.connected = true;
    clock
}

fn advising(dir: &std::path::Path) -> (Box<SpLogApp>, Clock) {
    let mut app = status_app(dir);
    let clock = prepare(&mut app);
    (app, clock)
}

fn spot(call: &str, khz: f64, comment: &str, by: &str, clock: &Clock) -> DxSpot {
    let mut spot = s9_spot(call, khz, comment);
    spot.spotter = by.to_string();
    spot.received_at = clock.now().unix;
    spot
}

/// Spoty testowe ze statusami, zgłoszone przez `SP7VV`.
fn hear_all(app: &mut SpLogApp, clock: &Clock) {
    for (call, khz, comment, _) in SPOTS {
        app.ingest_spot(spot(call, khz, comment, "SP7VV", clock));
    }
}

fn calls(app: &SpLogApp) -> Vec<&str> {
    let list = app.cluster.advice.list.iter();
    list.map(|advice| advice.spot.dx_call.as_str()).collect()
}

/// Lista po przeliczeniu, niezależnie od odstępu 10 s.
fn listed(app: &mut SpLogApp) -> Vec<String> {
    app.cluster.advice.key = None;
    app.cluster.advice.computed = None;
    app.refresh_call_advice();
    calls(app).into_iter().map(str::to_string).collect()
}

/// Tylko potrzebne stacje, od najważniejszej; bez własnego znaku, historii `sh/dx`,
/// częstotliwości spoza pasm, starych spotów i pasm, na których stacja nie nadaje.
#[test]
fn v160_3b_only_needed_stations_reach_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    hear_all(&mut app, &clock);
    let needed = ["JA1XX", "DL2XX", "DL3XX", "DL4XX"];
    assert_eq!(listed(&mut app), needed);

    let mut history = spot("JA2XX", 14_011.0, "CW", "SP7VV", &clock);
    history.origin.history = true;
    app.ingest_spot(history);
    let mut old = spot("JA3XX", 14_012.0, "CW", "SP7VV", &clock);
    old.received_at -= i64::from(SPOT_MINUTES) * 60 + 1;
    app.ingest_spot(old);
    app.ingest_spot(spot("JA/SP6INA", 14_013.0, "CW", "SP7VV", &clock));
    app.ingest_spot(spot("JA4XX", 13_900.0, "CW", "SP7VV", &clock));
    assert_eq!(app.cluster.spots.len(), SPOTS.len() + 4);
    assert_eq!(listed(&mut app), needed, "none of the four");
    app.config.call_advice.spot_minutes = 30;
    assert!(listed(&mut app).contains(&"JA3XX".to_string()));
    app.config.call_advice.spot_minutes = SPOT_MINUTES;

    app.config.call_advice.excluded_bands = vec!["15m".to_string()];
    assert_eq!(listed(&mut app), ["JA1XX", "DL3XX", "DL4XX"]);
    app.config.call_advice.excluded_modes = vec!["digital".to_string()];
    assert_eq!(listed(&mut app), ["JA1XX", "DL4XX"]);
    app.config.call_advice = CallAdviceSettings::default();

    app.hide_advice("JA1XX");
    assert_eq!(listed(&mut app), needed[1..]);
    clock.advance(600);
    assert_eq!(listed(&mut app), needed[1..]);
    clock.advance(3000);
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "SP7VV", &clock));
    assert_eq!(listed(&mut app), ["JA1XX"], "back after an hour");
    assert_eq!(app.cluster.advice.hidden.len(), 0);
}

/// Stacja jest na liście raz, na najlepszym paśmie; nowa referencja i mnożnik też są powodem.
#[test]
fn v160_3b_a_reference_and_a_multiplier_are_reasons_too() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    let mut park = f08_award_spot("DL5XX", 14_040.0, AwardProgram::Pota, "DE-0001");
    park.received_at = clock.now().unix;
    app.ingest_spot(park);
    app.ingest_spot(spot("DL2XX", 7_015.0, "CW", "SP7VV", &clock));
    app.ingest_spot(spot("DL2XX", 21_015.0, "CW", "SP7VV", &clock));
    assert_eq!(listed(&mut app), ["DL2XX", "DL5XX"]);
    let list = &app.cluster.advice.list;
    assert_eq!(list[0].spot.band, "15m", "a new band beats a new slot");
    let reference = list[1].facts.need.reference.as_deref();
    assert_eq!(reference, Some("POTA DE-0001"));

    let dir = tempfile::tempdir().unwrap();
    let mut app = super::contest_spots::contest_app(dir.path(), super::contest_spots::CQ_WW);
    let clock = prepare(&mut app);
    app.ingest_spot(spot("DL1AA", 14_020.0, "CW", "SP7VV", &clock));
    assert_eq!(listed(&mut app), ["DL1AA"], "worked before this contest");
    let need = app.cluster.advice.list[0].facts.need.contest;
    assert!(need.is_some_and(ContestNeed::is_mult), "{need:?}");
}

/// Najbliższy zgłaszający: skimmer, człowiek i własny odbiornik; samospot nic nie mówi. Do
/// tego odbiorcy operatora w kraju stacji.
#[test]
fn v160_3b_the_facts_say_who_hears_whom() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    let at = clock.now().unix;
    let heard = |app: &mut SpLogApp| {
        listed(app);
        app.cluster.advice.list[0].facts.heard_here.clone()
    };
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "JA1XX", &clock));
    assert_eq!(heard(&mut app), None, "a spot of its own");
    let mut skimmer = spot("JA1XX", 14_010.0, "CW", "K3LR-#", &clock);
    skimmer.is_skimmer = true;
    skimmer.rbn = Some(Box::new(RbnInfo {
        skimmer: "K3LR-#".to_string(),
        ..RbnInfo::default()
    }));
    app.ingest_spot(skimmer);
    let found = heard(&mut app).unwrap();
    assert_eq!((found.by.as_str(), found.at), ("K3LR", at));
    assert!(found.km.is_some_and(|km| km > 6000), "{found:?}");
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "DL8TST", &clock));
    assert_eq!(heard(&mut app).unwrap().by, "DL8TST");
    let mut decode = spot("JA1XX", 14_010.0, "FT8", "WSJT-X", &clock);
    decode.origin =
        crate::cluster::aggregator::SpotOrigin::new(crate::cluster::aggregator::SpotSource::Wsjtx);
    app.ingest_spot(decode);
    let own = HeardHere {
        by: "WSJT-X".to_string(),
        km: None,
        at,
    };
    assert_eq!(heard(&mut app), Some(own));

    let there = |app: &SpLogApp| app.cluster.advice.list[0].facts.heard_there;
    assert_eq!(there(&app), None, "no data");
    app.poll_hearing();
    let mut far = psk("K1TST", "SP6INA", "FN42");
    let mut near = psk("JA7TST", "SP6INA", "PM95");
    (far.at, near.at) = (at, at);
    app.accept_reports(reports("SP6INA", vec![far]), at);
    listed(&mut app);
    assert_eq!(there(&app), Some(HeardThere { near: 0, all: 1 }));
    app.accept_reports(reports("SP6INA", vec![near]), at);
    listed(&mut app);
    assert_eq!(there(&app), Some(HeardThere { near: 1, all: 2 }));
}

/// Pusta lista mówi, czego brakuje.
#[test]
fn v160_3b_an_empty_list_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    let clock = prepare(&mut app);
    let ctx = egui::Context::default();
    let shown = |app: &mut SpLogApp| {
        app.cluster.advice.key = None;
        app.cluster.advice.computed = None;
        texts(&s17g_frame(&ctx, app, Vec::new(), &mut view)).join("\n")
    };
    let text = |key| tr(key, Language::En);
    assert!(shown(&mut app).contains(text(key::ADVICE_EMPTY_LOADING)));
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.cluster.connected = false;
    assert!(shown(&mut app).contains(text(key::ADVICE_EMPTY_CLUSTER)));
    app.cluster.connected = true;
    assert!(shown(&mut app).contains(text(key::ADVICE_EMPTY_NOTHING)));
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "SP7VV", &clock));
    assert!(shown(&mut app).contains("1. JA1XX · Japan · 14010.0 kHz · CW"));
}

/// Wiele klatek ze zmieniającą się listą nie wysyła nic do radia ani rotora. Dopiero klik
/// stroi, i to na stację widoczną w chwili kliknięcia.
#[tokio::test]
async fn v160_3b_only_a_click_commands_the_radio_and_the_rotator() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    let (runtime, _rig, log) = counting_runtime(true).await;
    app.cat.runtime = runtime;
    let rotator = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    rotator.set_nonblocking(true).unwrap();
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = rotator.local_addr().unwrap().port();
    log.lock().unwrap().clear();
    let before = (app.entry.callsign.clone(), app.cat.rig_state.frequency_hz);

    let ctx = egui::Context::default();
    let mut lists = std::collections::HashSet::new();
    for step in 0..120_u32 {
        let (call, khz) = (
            format!("JA{}X{step}", step % 10),
            14_001.0 + f64::from(step),
        );
        app.ingest_spot(spot(&call, khz, "CW", "SP7VV", &clock));
        clock.advance(6);
        s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
        lists.insert(calls(&app).join(" "));
        tokio::task::yield_now().await;
    }
    assert!(lists.len() > 30, "the list keeps changing: {}", lists.len());
    drop(app.cat.runtime.hub().lock().await);
    assert_eq!(*log.lock().unwrap(), [] as [String; 0], "no radio command");
    let silent = rotator.accept().map(|_| ()).unwrap_err().kind();
    assert_eq!(silent, std::io::ErrorKind::WouldBlock, "no rotator command");
    let after = (app.entry.callsign.clone(), app.cat.rig_state.frequency_hz);
    assert_eq!(after, before);

    let visible = app.cluster.advice.list[1].spot.clone();
    let go = tr(key::ADVICE_GO, Language::En);
    s17g_click_text(&ctx, &mut app, go, 1, &mut view);
    assert_eq!(app.entry.callsign, visible.dx_call);
    tokio::task::yield_now().await;
    drop(app.cat.runtime.hub().lock().await);
    assert_ne!(log.lock().unwrap().len(), 0, "the click tunes");

    let route = app.cluster.advice.list[0].route.unwrap();
    let turn = Msg::new(key::MAP_TURN_LONG).arg("bearing", format!("about {:.0}", route.long_deg));
    s17g_click_text(&ctx, &mut app, &turn.text(Language::En), 0, &mut view);
    let mut connected = false;
    for _ in 0..200 {
        connected = connected || rotator.accept().is_ok();
        if connected {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(connected, "the click turns the antenna");
}

/// Lista nie przestawia się pod wskaźnikiem ani przy zaznaczeniu klawiaturą.
#[tokio::test]
async fn v160_3b_the_list_waits_while_the_operator_points_at_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    app.ingest_spot(spot("DL4XX", 7_010.0, "CW", "SP7VV", &clock));
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(calls(&app), ["DL4XX"]);
    let go = tr(key::ADVICE_GO, Language::En);
    let waiting = tr(key::ADVICE_WAITING, Language::En);
    let place = |app: &mut SpLogApp| {
        let shapes = s17g_frame(&ctx, app, Vec::new(), &mut view);
        (s17g_text_rects(&shapes, go)[0].center(), shapes)
    };
    let (pos, _) = place(&mut app);

    // Nowa, ważniejsza stacja przychodzi w tej samej klatce, w której wskaźnik wchodzi na listę.
    clock.advance(60);
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "SP7VV", &clock));
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(pos)],
        &mut view,
    );
    let (still, shapes) = place(&mut app);
    assert_eq!((calls(&app), still), (vec!["DL4XX"], pos), "nothing moves");
    assert!(texts(&shapes).iter().any(|text| text == waiting));
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(pos, true)], &mut view);
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(pos, false)], &mut view);
    assert_eq!(app.entry.callsign, "DL4XX", "the visible station");
    let away = egui::Event::PointerGone;
    s17g_frame(&ctx, &mut app, vec![away], &mut view);
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(calls(&app), ["JA1XX", "DL4XX"], "now it changes");

    // Klawiatura: przycisk listy ma fokus.
    let mut frames = 0;
    let focused = |app: &SpLogApp| {
        let id = ctx.memory(egui::Memory::focused);
        id.is_some_and(|id| app.cluster.advice.widgets.contains(&id))
    };
    while !focused(&app) {
        let tab = s17g_key_tap(egui::Key::Tab, egui::Modifiers::NONE);
        s17g_frame(&ctx, &mut app, tab, &mut view);
        frames += 1;
        assert!(frames < 50, "Tab reaches the list");
    }
    clock.advance(60);
    app.hide_advice("JA1XX");
    app.ingest_spot(spot("DL2XX", 21_010.0, "CW", "SP7VV", &clock));
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(calls(&app), ["JA1XX", "DL4XX"], "the focus is in the list");
    ctx.memory_mut(egui::Memory::stop_text_input);
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(calls(&app), ["DL2XX", "DL4XX"]);
}

/// Przy 5000 spotów i 50 nowych na sekundę lista liczy się najwyżej raz na 10 s, a zamknięte
/// okno i ukryty kafelek nie liczą nic.
#[test]
fn v160_3b_the_list_is_counted_at_most_every_ten_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    app.config.cluster_spots.max_spots = 5000;
    let spots = (0..5000_u32).map(|i| {
        let khz = 14_000.0 + f64::from(i % 300);
        spot(&format!("DL{}X{i}", i % 10), khz, "CW", "SP7VV", &clock)
    });
    app.cluster.spots.replace_all(spots.collect());
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(app.cluster.advice.builds, 1);
    for second in 0..30_u32 {
        for i in 0..50 {
            let khz = 21_000.0 + f64::from(i);
            app.ingest_spot(spot(&format!("DL9X{second}"), khz, "CW", "SP7VV", &clock));
        }
        clock.advance(1);
        s17g_warm_up(&ctx, &mut app, &mut view);
    }
    assert_eq!(app.cluster.advice.builds, 4, "after 10, 20 and 30 s");
    clock.advance(1);
    s17g_warm_up(&ctx, &mut app, &mut view);
    let builds = app.cluster.advice.builds;
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(app.cluster.advice.builds, builds, "nothing changed");

    let mut windows = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.render_advanced_module_windows(ui.ctx());
    };
    app.close_tile(Tile::Assistant.id());
    clock.advance(60);
    s17g_warm_up(&ctx, &mut app, &mut windows);
    assert_eq!(app.cluster.advice.builds, builds, "the window is closed");
    app.open_tile(Tile::Assistant);
    s17g_warm_up(&ctx, &mut app, &mut windows);
    assert_eq!(app.cluster.advice.builds, builds + 1, "the window is open");
}

/// Każdy język: zdania z powodem, punkty wszystkich składników i nazwy kontrolek.
#[test]
fn v160_3b_every_position_explains_itself_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "DL8TST", &clock));
    app.poll_hearing();
    let mut heard = psk("JA7TST", "SP6INA", "PM95");
    heard.at = clock.now().unix;
    app.accept_reports(reports("SP6INA", vec![heard]), clock.now().unix);
    clock.advance(180);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        s17g_warm_up(&ctx, &mut app, &mut view);
        let score = app.cluster.advice.list[0].score;
        let total = Msg::new(key::ADVICE_POINTS).arg("points", score.total());
        s17g_click_text(&ctx, &mut app, &total.text(lang), 0, &mut view);
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
        let shown = texts(&shapes).join("\n");
        let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        let hears = Msg::new(key::ADVICE_HEARD_THERE)
            .arg("band", "20m")
            .arg("country", "Japan")
            .arg("n", 1)
            .text(lang);
        let country = tr(key::CLUSTER_STATUS_NEW_DXCC, lang);
        let model = tr(key::ADVICE_MODEL_NO_DATA, lang);
        for text in ["DL8TST", hears.as_str(), country, model] {
            assert!(shown.contains(text), "{lang:?} {text}: {shown}");
        }
        for name in [
            key::ADVICE_PART_NEED,
            key::ADVICE_PART_HEARD_HERE,
            key::ADVICE_PART_HEARD_THERE,
            key::ADVICE_PART_MODEL,
            key::ADVICE_PART_TWILIGHT,
            key::ADVICE_PART_FRESHNESS,
        ] {
            assert!(shown.contains(tr(name, lang)), "{lang:?} {name:?}");
        }
        let need = score.parts().find(|(part, _)| *part == Part::Need);
        assert_eq!(need, Some((Part::Need, 100)));

        let ctx = egui::Context::default();
        let mut tree = None;
        for _ in 0..2 {
            tree = Some(capture_tree(&ctx, Vec::new(), |ui| view(&mut app, ui)));
        }
        assert_eq!(tree.unwrap().unnamed_controls().len(), 0, "{lang:?}");
    }
}

/// Stacja z listy ma na mapie pierścień i numer; klik na mapie zaznacza ją na liście. Bez
/// widocznej listy mapa nic nie wyróżnia.
#[tokio::test]
async fn v160_3b_the_map_and_the_list_point_at_the_same_station() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = advising(dir.path());
    app.world_map.show_window = false;
    app.ingest_spot(spot("JA1XX", 14_010.0, "CW", "SP7VV", &clock));
    let ctx = egui::Context::default();
    let mut both = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        egui::Panel::right("advice")
            .exact_size(300.0)
            .show(ui, |ui| view(app, ui));
        map_view(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut both);
    let marks = |app: &SpLogApp| crate::gui::call_advice_view::marks(app, &ctx);
    let coords = app.cluster.spots[0].coords.unwrap();
    assert_eq!(marks(&app), [(1, coords, false)]);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut both);
    let number = s17g_text_rects(&shapes, "1")[0];
    let pos = number.left_center() - egui::vec2(12.0, 8.0);
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(pos)],
        &mut both,
    );
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(pos, true)], &mut both);
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(pos, false)], &mut both);
    assert_eq!(app.cluster.advice.selected.as_deref(), Some("JA1XX"));
    s17g_frame(&ctx, &mut app, Vec::new(), &mut both);
    assert_eq!(marks(&app), [(1, coords, true)]);
    let mut only_map = |app: &mut SpLogApp, ui: &mut egui::Ui| map_view(app, ui);
    s17g_warm_up(&ctx, &mut app, &mut only_map);
    assert_eq!(marks(&app), [], "the list is not visible");
}

/// Stare ustawienia i profile: zamknięty asystent zostaje zamknięty, a nowe pola mają wartości
/// domyślne.
#[test]
fn v160_3b_the_assistant_tile_keeps_the_old_switch() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value.as_object_mut().unwrap().remove("call_advice");
    for open in [true, false] {
        value["operator_assistant_enabled"] = open.into();
        let config: AppConfig = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(config.call_advice, CallAdviceSettings::default());
        let mut views = ViewsState::from_config(&config);
        let panel = views.panel(Tile::Assistant);
        assert_eq!((panel.visible, panel.floating), (open, true));
        views.set_module_panels(&std::collections::BTreeMap::new());
        let panel = views.panel(Tile::Assistant);
        assert_eq!(panel.visible, open, "a profile without the assistant");
        let saved = views.module_panels();
        assert_eq!(saved["assistant"].visible, open);
        views.panel_mut(Tile::Assistant).visible = !open;
        views.set_module_panels(&saved);
        assert_eq!(views.panel(Tile::Assistant).visible, open);
    }
    value["call_advice"] = serde_json::json!({"excluded_modes": ["phone", "later"], "x": 1});
    let config: AppConfig = serde_json::from_value(value).unwrap();
    let settings = &config.call_advice;
    assert_eq!(settings.spot_minutes, SPOT_MINUTES);
    assert!(!settings.allows("20m", Some(1)) && settings.allows("20m", Some(0)));
    assert!(settings.allows("20m", None), "an unknown mode");
}
