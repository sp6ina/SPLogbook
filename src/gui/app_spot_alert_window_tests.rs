// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy okna „Alerty spotów” (`v1.6.0` #1, `1D`): lista i edycja reguł, podgląd, historia, cisza,
//! czytnik ekranu oraz LoTW na liście spotów i panoramie.

use super::bandmap_status::bandmap_app;
use super::spot_alerts::{calls, heard, history, node, now, only_rule, send, settle_lotw, toasts};
use super::spot_status::{SPOTS, list_spots, status_app};
use super::*;
use crate::cloud::updater::DatabaseUpdater;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::lotw_users::LotwListError;
use crate::core::spot_alert::rule::MAX_RULES;
use crate::core::spot_alert::{
    AlertConditions, AlertRule, Condition, LotwCondition, RuleProblem, Silence, SpotAlertSettings,
    StarterRule,
};
use crate::core::spot_need::SpotNeed;
use crate::gui::bandmap::pane_view;
use crate::gui::spot_alert_window::{render_spot_alerts_body, render_spot_alerts_window};
use crate::gui::state::spot_alerts::AlertTab;
use crate::media::sounds::played;
use egui::accesskit::{Live, Role};

fn window(app: &mut SpLogApp, ui: &mut egui::Ui) {
    render_spot_alerts_window(app, ui.ctx());
}

fn body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    render_spot_alerts_body(app, ui);
}

fn cluster_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::cluster_panel::render_cluster_body(app, ui);
}

/// Duży ekran, żeby całe okno było widoczne bez przewijania.
fn frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
    view: V150View,
) -> crate::gui::a11y::audit::A11yTree {
    ctx.enable_accesskit();
    let size = egui::vec2(900.0, 4000.0);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| view(app, ui));
    output.textures_delta.clear();
    let update = output.platform_output.accesskit_update.unwrap();
    crate::gui::a11y::audit::A11yTree::from_update(&update)
}

fn settle(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: V150View,
) -> crate::gui::a11y::audit::A11yTree {
    for _ in 0..3 {
        let _ = frame(ctx, app, Vec::new(), view);
    }
    frame(ctx, app, Vec::new(), view)
}

fn click(ctx: &egui::Context, app: &mut SpLogApp, view: V150View, name: &str) {
    let events = settle(ctx, app, view).click_events(name);
    let _ = frame(ctx, app, events, view);
}

fn titles(app: &SpLogApp) -> Vec<String> {
    let rules = app.config.spot_alerts.rules.iter();
    rules.map(|rule| rule.title(Language::En)).collect()
}

fn saved(app: &SpLogApp) -> SpotAlertSettings {
    let config = AppConfig::load_from_file(&app.paths.config_file_path).unwrap();
    config.spot_alerts
}

fn en(name: crate::core::i18n::Key) -> &'static str {
    tr(name, Language::En)
}

/// Przyciski listy: kolejność, dodanie, powielenie, usunięcie z cofnięciem i przywrócenie
/// zestawu. Każda zmiana jest w pliku ustawień.
#[test]
fn v160_1d_rules_are_edited_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    let starters = StarterRule::ALL.map(|rule| rule.name(Language::En).to_string());
    assert_eq!(titles(&app), starters);

    click(&ctx, &mut app, body, "2. New band or slot");
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_UP));
    assert_eq!(
        titles(&app)[..2],
        [starters[1].clone(), starters[0].clone()]
    );
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DOWN));
    assert_eq!(titles(&app), starters);

    click(&ctx, &mut app, body, "Enabled: New band or slot");
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DUPLICATE));
    assert_eq!(titles(&app)[2], "New band or slot (copy)");
    let copy = app.config.spot_alerts.rules[2].known().unwrap().clone();
    assert!(copy.enabled && copy.starter.is_none() && copy.id >= 100);
    assert_eq!(copy.when, StarterRule::BandOrSlot.rule().when);

    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DELETE));
    click(&ctx, &mut app, body, "1. New country (ATNO)");
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DELETE));
    assert_eq!(titles(&app), starters[1..]);
    assert_eq!(saved(&app), app.config.spot_alerts);
    // Usunięta reguła startowa nie wraca sama.
    assert_eq!(saved(&app).rules.len(), starters.len() - 1);
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_UNDO));
    assert_eq!(titles(&app), starters);
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DELETE));
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_RESTORE));
    assert_eq!(titles(&app).last(), Some(&starters[0]));

    click(&ctx, &mut app, body, en(key::ALERTS_RULE_ADD));
    let added = app.config.spot_alerts.rules.last().unwrap();
    assert_eq!(added.title(Language::En), en(key::ALERTS_NEW_RULE));
    let last = app.config.spot_alerts.rules.len() - 1;
    let problem = app.config.spot_alerts.problem(last);
    assert_eq!(problem, Some(RuleProblem::NoConditions));
    let texts = settle(&ctx, &mut app, body).label_texts();
    let why = en(key::ALERTS_PROBLEM_NO_CONDITIONS);
    assert!(texts.iter().any(|text| text == why), "{texts:?}");
    assert_eq!(saved(&app), app.config.spot_alerts);
}

/// Warunki ustawia się w sekcjach edytora; znaki są rozdzielane po przecinku i spacji.
#[test]
fn v160_1d_conditions_are_set_in_the_editor() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    app.config.spot_alerts.rules.clear();
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_ADD));
    for section in [
        key::ALERTS_SECTION_STATUS,
        key::ALERTS_SECTION_STATION,
        key::ALERTS_SECTION_BAND,
        key::ALERTS_SECTION_SOURCE,
    ] {
        click(&ctx, &mut app, body, en(section));
    }
    for name in ["Award status: ✨ new band", "Bands: 40m", "Mode class: CW"] {
        click(&ctx, &mut app, body, name);
    }
    click(&ctx, &mut app, body, en(key::ALERTS_COND_HUMANS));
    for (field, typed) in [
        (key::ALERTS_COND_CALLS, "dl*, vp8* 3y0j"),
        (key::ALERTS_COND_COUNTRIES, "JA"),
    ] {
        click(&ctx, &mut app, body, en(field));
        let events = vec![egui::Event::Text(typed.to_string())];
        let _ = frame(&ctx, &mut app, events, body);
    }
    click(&ctx, &mut app, body, en(key::ALERTS_COUNTRY_ADD));
    let tree = settle(&ctx, &mut app, body);
    let buttons = tree.names_with_role(Role::Button);
    assert!(buttons.iter().any(|name| name == "Remove country: Japan"));
    let expected = AlertConditions {
        needs: vec![SpotNeed::NewBand],
        bands: vec!["40m".to_string()],
        modes: vec![crate::cluster::spot_info::SpotCategory::Cw],
        humans_only: true,
        countries: vec![339],
        ..calls(&["DL*", "VP8*", "3Y0J"])
    };
    let rule = app.config.spot_alerts.rules[0].known().unwrap();
    assert_eq!(rule.when, expected);
    assert_eq!(saved(&app), app.config.spot_alerts);
}

/// Podgląd liczy tyle spotów, ile naprawdę zaalarmuje, i mówi, którego warunku brakuje. Niczego
/// nie odtwarza i nie dopisuje do historii.
#[test]
fn v160_1d_the_preview_agrees_with_the_alerts_and_stays_silent() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let needed = |needs: &[SpotNeed]| AlertConditions {
        needs: needs.to_vec(),
        ..AlertConditions::default()
    };
    let rules = [
        needed(&[SpotNeed::Atno]),
        needed(&[SpotNeed::NewBand, SpotNeed::NewSlot, SpotNeed::Unconfirmed]),
        calls(&["DL*"]),
        AlertConditions {
            bands: vec!["20m".to_string()],
            ..calls(&["DL*", "K*"])
        },
        AlertConditions {
            min_reports: Some(2),
            ..calls(&["*"])
        },
    ];
    let _ = played::take();
    for when in rules {
        app.cluster.spots.clear();
        app.cluster.alerts.engine.forget_repeats();
        app.cluster.alerts.engine.clear_history();
        let node = node(&mut app);
        only_rule(&mut app, when.clone());
        app.config.spot_alerts.muted = true;
        let spots = SPOTS.map(|(call, khz, comment, _)| heard(call, khz, comment));
        send(&mut app, &node, &spots);
        let alerts = history(&app).len();
        app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
        app.update_alert_preview(&when, now());
        let preview = &app.cluster.alerts.window.preview;
        assert!(!preview.pending);
        assert_eq!(preview.matching, alerts, "{when:?}");
        assert_eq!(history(&app).len(), alerts, "the preview is not an alert");
        assert_eq!(toasts(&app), Vec::<String>::new());
    }
    assert_eq!(played::take(), []);

    // Nowe zgłoszenie dopełnia warunek także w podglądzie.
    let when = AlertConditions {
        min_reports: Some(2),
        ..calls(&["*"])
    };
    let node = node(&mut app);
    let mut second = heard("DL5XX", 14_040.0, "CW");
    second.spotter = "SP8AAA".to_string();
    send(&mut app, &node, &[second]);
    app.update_alert_preview(&when, now());
    assert_eq!(app.cluster.alerts.window.preview.matching, 1);

    let when = AlertConditions {
        needs: vec![SpotNeed::Atno],
        bands: vec!["20m".to_string()],
        lotw: Some(LotwCondition {
            max_days: 30,
            base_call: false,
        }),
        ..AlertConditions::default()
    };
    let spot = heard("DL2XX", 21_010.0, "CW");
    assert_eq!(
        app.unmet_conditions(&when, &spot, now()),
        [Condition::Need, Condition::Bands, Condition::Lotw]
    );
    settle_lotw(&mut app);
    let ctx = egui::Context::default();
    only_rule(&mut app, when);
    app.cluster.alerts.window.checked_call = "dl2xx".to_string();
    // Podgląd jest nad warunkami.
    let tree = settle(&ctx, &mut app, body);
    let places = tree.label_texts();
    let place = |wanted: &str| places.iter().position(|text| text == wanted).unwrap();
    assert!(place(en(key::ALERTS_PREVIEW_TITLE)) < place(en(key::ALERTS_RULE_NAME)));
    let texts = settle(&ctx, &mut app, body).label_texts();
    for expected in [
        "✗ Award status: not met",
        "✗ Bands: not met",
        "The rule does not match: DL2XX · 15m · 21010.0 kHz",
    ] {
        assert!(texts.iter().any(|text| text == expected), "{texts:?}");
    }
    let missing = Msg::new(key::ALERTS_LOTW_MISSING)
        .arg("command", en(key::REF_UPDATE_ONLINE_DBS))
        .text(Language::En);
    assert!(texts.contains(&missing), "{texts:?}");
}

/// Dopóki wątek czyta plik LoTW, okno mówi, że lista się wczytuje; dopiero potem, że jej brakuje.
#[test]
fn v160_2b_the_lotw_list_is_loading_before_it_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let when = AlertConditions {
        lotw: Some(LotwCondition {
            max_days: 30,
            base_call: false,
        }),
        ..calls(&["DL*"])
    };
    only_rule(&mut app, when);
    let path = app.database_dir().join(crate::core::lotw_users::FILE_NAME);
    let reader = app.cluster.alerts.lotw.load_from_test(&path);
    let text = |name| {
        Msg::new(name)
            .arg("command", en(key::REF_UPDATE_ONLINE_DBS))
            .text(Language::En)
    };
    let loading = text(key::ALERTS_LOTW_LOADING);
    let missing = text(key::ALERTS_LOTW_MISSING);
    let ctx = egui::Context::default();
    let shown = |app: &mut SpLogApp| {
        app.poll_spot_alerts(now());
        let texts = settle(&ctx, app, body).label_texts();
        (texts.contains(&loading), texts.contains(&missing))
    };
    assert_eq!(shown(&mut app), (true, false));
    reader.send(Err(LotwListError::Missing)).unwrap();
    assert_eq!(shown(&mut app), (false, true));
}

/// Długa lista jest sprawdzana po kawałku, a potem tylko nowe spoty.
#[test]
fn v160_1d_the_preview_checks_a_long_list_in_parts() {
    use crate::gui::spot_alert_preview::RulePreview;
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let total = RulePreview::PER_FRAME * 2 + 10;
    let spots: Vec<_> = (0..total)
        .map(|n| heard(&format!("DL{n}X"), 14_000.0 + n as f64 / 10.0, "CW"))
        .collect();
    app.cluster.spots.replace_all(spots);
    let when = calls(&["DL*"]);
    let mut counted = Vec::new();
    for _ in 0..3 {
        app.update_alert_preview(&when, now());
        let preview = &app.cluster.alerts.window.preview;
        counted.push((preview.matching, preview.pending));
    }
    let part = RulePreview::PER_FRAME;
    assert_eq!(counted, [(part, true), (2 * part, true), (total, false)]);
    app.update_alert_preview(&calls(&["DL1X"]), now());
    app.update_alert_preview(&calls(&["DL1X"]), now());
    app.update_alert_preview(&calls(&["DL1X"]), now());
    assert_eq!(app.cluster.alerts.window.preview.matching, 1);
}

/// Historia: przycisk przy znaku stroi jak klik na liście, a wpis mówi, że spotu już nie ma albo
/// że stacja jest zrobiona. Otwarcie historii zeruje licznik przy dzwonku.
#[tokio::test]
async fn v160_1d_the_history_tunes_and_marks_old_entries() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    only_rule(&mut app, calls(&["JA*", "DL*"]));
    let spots = [
        heard("JA1XX", 14_010.0, "CW UP 2"),
        heard("DL1AA", 14_020.0, "CW"),
    ];
    send(&mut app, &node, &spots);
    let ctx = egui::Context::default();
    let open = settle(&ctx, &mut app, cluster_view).names_with_role(Role::Button);
    let unread = "Spot alerts, unread: 2";
    assert!(open.iter().any(|name| name == unread), "{open:?}");
    click(&ctx, &mut app, cluster_view, unread);
    assert!(app.cluster.alerts.window.open);
    assert_eq!(app.cluster.alerts.window.tab, AlertTab::History);

    let window_ctx = egui::Context::default();
    let texts = settle(&window_ctx, &mut app, window).label_texts();
    assert_eq!(app.cluster.alerts.engine.unread(), 0);
    let worked = format!("[{}]", en(key::ALERTS_HISTORY_WORKED));
    let expired = format!("[{}]", en(key::ALERTS_HISTORY_EXPIRED));
    let count = |texts: &[String], wanted: &str| texts.iter().filter(|t| *t == wanted).count();
    assert_eq!((count(&texts, &worked), count(&texts, &expired)), (1, 0));
    let why = "Mine (Callsigns) · SP9XYZ";
    assert_eq!(count(&texts, why), 2, "{texts:?}");
    assert_eq!(count(&texts, "⭐ new country (ATNO)"), 1, "{texts:?}");
    let before = app.cat.rig_state.frequency_hz;
    assert_ne!(before, 14_010_000, "the alert did not tune");

    app.cluster.spots.clear();
    let texts = settle(&window_ctx, &mut app, window).label_texts();
    assert_eq!(count(&texts, &expired), 2);
    click(&window_ctx, &mut app, window, "Tune to JA1XX, 14010.0 kHz");
    assert_eq!(app.cat.rig_state.frequency_hz, 14_010_000);
    assert_eq!(app.entry.callsign, "JA1XX");
    assert_eq!(app.entry.mode, "CW");
    assert!(app.cat.rig_state.split_enabled, "UP 2 from the comment");
}

/// Wyciszenie na czas, do odwołania i włączenie dźwięków.
#[test]
fn v160_1d_the_silence_buttons() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    let silence = |app: &mut SpLogApp| {
        let moment = app.alert_moment(now());
        let settings = app.config.spot_alerts.clone();
        app.cluster.alerts.engine.silence(&settings, moment)
    };
    click(&ctx, &mut app, body, en(key::ALERTS_MUTE_15_MIN));
    let Some(Silence::Until(until)) = silence(&mut app) else {
        panic!("not muted")
    };
    assert!((14 * 60..=15 * 60).contains(&(until - now())));
    click(&ctx, &mut app, body, en(key::ALERTS_MUTE_ALWAYS));
    assert_eq!(silence(&mut app), Some(Silence::Muted));
    assert!(saved(&app).muted);
    click(&ctx, &mut app, body, en(key::ALERTS_UNMUTE));
    assert_eq!(silence(&mut app), None);
    assert!(!saved(&app).muted);
}

/// W każdym języku i na każdej zakładce wszystkie kontrolki mają nazwę, a do przycisków i pól
/// dochodzi się klawiszem `Tab`.
#[test]
fn v160_1d_a11y_the_window_is_named_and_works_from_the_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    send(&mut app, &node, &[heard("JA1XX", 14_010.0, "CW")]);
    // Reguła z każdym warunkiem: wszystkie sekcje edytora są otwarte.
    let when = AlertConditions {
        needs: vec![SpotNeed::Atno],
        bands: vec!["20m".to_string()],
        countries: vec![339],
        min_reports: Some(2),
        max_skimmer_km: Some(1000),
        lotw: Some(LotwCondition {
            max_days: 30,
            base_call: true,
        }),
        ..calls(&["JA*"])
    };
    only_rule(&mut app, when);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        for tab in [AlertTab::Rules, AlertTab::History, AlertTab::Limits] {
            app.cluster.alerts.window.open = true;
            app.cluster.alerts.window.tab = tab;
            let tree = settle(&egui::Context::default(), &mut app, window);
            v150_assert_named(&format!("{lang:?} {tab:?}"), &tree);
        }
    }
    app.gui.appearance.language = Language::En;
    app.cluster.alerts.window.tab = AlertTab::Rules;
    let ctx = egui::Context::default();
    let _ = settle(&ctx, &mut app, body);
    let mut visited = std::collections::BTreeSet::new();
    for _ in 0..150 {
        let tab = s17g_key_tap(egui::Key::Tab, egui::Modifiers::NONE);
        let tree = frame(&ctx, &mut app, tab, body);
        if let Some(focused) = ctx.memory(egui::Memory::focused) {
            visited.insert(tree.name(focused));
        }
    }
    for name in [
        "Enabled: Mine",
        "1. Mine",
        "Add rule",
        "Delete rule",
        "Rule name",
        "Callsigns",
        "Award status: ⭐ new country (ATNO)",
        "Bands: 20m",
        "Source of the spot: RBN skimmers",
        "Sound",
        "Do not repeat for (min)",
        "Check a callsign from the list",
        "Mute for 15 min",
        "History",
    ] {
        assert!(visited.contains(name), "{name} not in {visited:?}");
    }
}

/// Alert jest komunikatem grzecznym, nie przenosi fokusu, a seria nie zalewa czytnika.
#[test]
fn v160_1d_a11y_alerts_are_polite_and_limited() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    only_rule(&mut app, calls(&["JA*"]));
    let view: V150View = |app, ui| {
        let _ = ui.button(tr(key::ALERTS_WINDOW_TITLE, Language::En));
        app.render_toasts(ui.ctx());
    };
    let ctx = egui::Context::default();
    let tab = s17g_key_tap(egui::Key::Tab, egui::Modifiers::NONE);
    let _ = frame(&ctx, &mut app, tab, view);
    let focused = ctx.memory(egui::Memory::focused);
    let spots: Vec<_> = (0..200)
        .map(|n| heard(&format!("JA{n}X"), 14_010.0, "CW"))
        .collect();
    send(&mut app, &node, &spots);
    let tree = settle(&ctx, &mut app, view);
    let spoken: Vec<_> = tree
        .live_regions()
        .into_iter()
        .filter(|(_, _, text)| text.contains("— Mine"))
        .collect();
    assert!(spoken.iter().all(|(live, ..)| *live == Live::Polite));
    let region = spoken.iter().find(|(_, role, _)| *role == Role::Status);
    let text = &region.unwrap().2;
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains("⭐ new country (ATNO): JA0X · 20m · 14010.0 kHz — Mine"));
    assert_eq!(ctx.memory(egui::Memory::focused), focused);
}

fn load_lotw(app: &mut SpLogApp, list: &str) {
    let path = app.database_dir().join("lotw-user-activity.csv");
    DatabaseUpdater::store_lotw_users(&path, list.as_bytes()).unwrap();
    app.cluster.alerts.lotw.reload();
    settle_lotw(app);
}

/// Data wysłania do LoTW jest w kolumnie i podpowiedzi, a znak podstawowy to osobna odpowiedź.
/// Filtr działa na liście i panoramie, podaje liczbę ukrytych i bez listy niczego nie ukrywa.
#[test]
fn v160_1d_lotw_users_on_the_list_and_the_band_map() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    list_spots(&mut app);
    let shown = |app: &mut SpLogApp| {
        let ctx = egui::Context::default();
        let texts = settle(&ctx, app, cluster_view).label_texts();
        texts.join("\n")
    };
    app.config.cluster_spots.lotw_only = true;
    let texts = shown(&mut app);
    assert!(!texts.contains(en(key::ALERTS_LOTW_COLUMN)), "no list yet");
    assert!(!texts.contains("Hidden by"), "nothing is hidden: {texts}");

    load_lotw(
        &mut app,
        "JA1XX,2026-05-04,10:00:00\nDL5XX,2020-01-02,10:00:00\n",
    );
    let texts = shown(&mut app);
    assert!(texts.contains("Hidden by the LoTW filter: 5"), "{texts}");
    assert!(texts.contains("2026-05-04") && texts.contains(en(key::ALERTS_LOTW_COLUMN)));
    app.config.bandmap.panes[0].source =
        crate::core::bandmap_view::BandSource::Fixed("20m".to_string());
    app.refresh_spot_statuses();
    let ctx = egui::Context::default();
    let mut draw = super::bandmap_status::bandmap_view;
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let view = pane_view(&app, &app.config.bandmap.panes[0]);
    assert_eq!(
        (view.spots.len(), view.hidden, view.hidden_by_lists.lotw),
        (2, 0, 3)
    );

    assert_eq!(
        app.lotw_line("JA1XX").unwrap(),
        "LoTW: last upload 2026-05-04"
    );
    let base = app.lotw_line("JA1XX/P").unwrap();
    assert_eq!(base, "The base callsign uses LoTW: last upload 2026-05-04");
    assert_eq!(app.lotw_upload_text("JA1XX"), "2026-05-04");
    assert_eq!(app.lotw_upload_text("JA1XX/P"), "", "another answer");
    assert!(app.hides_without_lotw("JA1XX/P"));
    assert_eq!(app.lotw_line("DL2XX"), None);
    app.config.cluster_spots.lotw_only = false;
    assert!(!app.hides_without_lotw("DL2XX"));
}

/// Reguła z nowszej wersji jest widoczna z wyjaśnieniem, ale nie da się jej włączyć ani edytować.
#[test]
fn v160_1d_an_unknown_rule_is_shown_but_not_edited() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let future = serde_json::json!({"id": 200, "name": "Aurora", "enabled": true, "aurora": 5});
    app.config.spot_alerts.rules = serde_json::from_value(serde_json::json!([future])).unwrap();
    let ctx = egui::Context::default();
    let tree = settle(&ctx, &mut app, body);
    let texts = tree.label_texts();
    let why = en(key::ALERTS_PROBLEM_UNREADABLE);
    assert!(texts.iter().any(|text| text == why), "{texts:?}");
    click(&ctx, &mut app, body, "Enabled: Aurora");
    let kept = serde_json::to_value(&app.config.spot_alerts.rules).unwrap();
    assert_eq!(kept, serde_json::json!([future]));
    let known = app.config.spot_alerts.rules[0].known();
    assert_eq!(known.map(|rule: &AlertRule| rule.id), None);
}

/// Numery reguł na liście, także nieczytelnych.
fn numbers(app: &SpLogApp) -> Vec<u64> {
    let rules = serde_json::to_value(&app.config.spot_alerts.rules).unwrap();
    let rules = rules.as_array().unwrap().iter();
    rules.map(|rule| rule["id"].as_u64().unwrap()).collect()
}

fn assert_unique(app: &SpLogApp) {
    let numbers = numbers(app);
    let unique: std::collections::HashSet<&u64> = numbers.iter().collect();
    assert_eq!(unique.len(), numbers.len(), "{numbers:?}");
}

/// `C-MED-01`: cofnięcie usunięcia nie daje dwóch reguł z tym samym numerem na żadnej drodze.
#[test]
fn v160_1d1_c_med_01_undo_never_repeats_a_number() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    // Usuń regułę zestawu → przywróć zestaw → cofnij.
    for command in [
        key::ALERTS_RULE_DELETE,
        key::ALERTS_RULE_RESTORE,
        key::ALERTS_RULE_UNDO,
    ] {
        click(&ctx, &mut app, body, en(command));
    }
    assert_eq!(
        app.config.spot_alerts.rules.len(),
        StarterRule::ALL.len() + 1
    );
    assert_unique(&app);
    // Usuń własną regułę → dodaj nową → cofnij; także z powieloną.
    for add in [key::ALERTS_RULE_ADD, key::ALERTS_RULE_DUPLICATE] {
        app.config.spot_alerts = SpotAlertSettings::default();
        for command in [
            add,
            key::ALERTS_RULE_DELETE,
            key::ALERTS_RULE_ADD,
            key::ALERTS_RULE_UNDO,
        ] {
            click(&ctx, &mut app, body, en(command));
        }
        assert_eq!(
            app.config.spot_alerts.rules.len(),
            StarterRule::ALL.len() + 2
        );
        assert_unique(&app);
    }
    // Reguła nieczytelna wraca bez zmian.
    let future = serde_json::json!({"id": 100, "name": "Aurora", "enabled": true, "aurora": 5});
    app.config.spot_alerts.rules = serde_json::from_value(serde_json::json!([future])).unwrap();
    for command in [
        key::ALERTS_RULE_DELETE,
        key::ALERTS_RULE_ADD,
        key::ALERTS_RULE_UNDO,
    ] {
        click(&ctx, &mut app, body, en(command));
    }
    let kept = serde_json::to_value(&app.config.spot_alerts.rules).unwrap();
    assert_eq!(kept[0], future);
    assert_unique(&app);
    assert_eq!(saved(&app), app.config.spot_alerts);
}

/// `C-MED-01`: przy pełnej liście przycisk cofnięcia jest nieaktywny, a okno mówi dlaczego i
/// której reguły to dotyczy.
#[test]
fn v160_1d1_c_med_01_undo_does_not_exceed_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    app.config.spot_alerts.rules = (0..MAX_RULES as u32)
        .map(|n| {
            let mut rule = StarterRule::NewCountry.rule();
            rule.id = 100 + n;
            rule.starter = None;
            rule.name = format!("Rule {n}");
            rule.into()
        })
        .collect();
    let blocked = |name: &str| {
        Msg::new(key::ALERTS_UNDO_NO_ROOM)
            .arg("name", name)
            .arg("count", MAX_RULES)
            .text(Language::En)
    };
    let told = |app: &mut SpLogApp, name: &str| {
        let texts = settle(&ctx, app, body).label_texts();
        texts.contains(&blocked(name))
    };
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DELETE));
    assert!(!told(&mut app, "Rule 0"), "there is room");
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_ADD));
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_UNDO));
    assert_eq!(app.config.spot_alerts.rules.len(), MAX_RULES);
    assert!(!titles(&app).contains(&"Rule 0".to_string()));
    assert!(told(&mut app, "Rule 0"));
    // Po usunięciu innej reguły cofnięcie dotyczy właśnie jej.
    click(&ctx, &mut app, body, "1. Rule 1");
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_DELETE));
    assert_eq!(app.config.spot_alerts.rules.len(), MAX_RULES - 1);
    click(&ctx, &mut app, body, en(key::ALERTS_RULE_UNDO));
    assert_eq!(titles(&app)[0], "Rule 1");
    assert_eq!(app.config.spot_alerts.rules.len(), MAX_RULES);
    assert_unique(&app);
}

/// `C-LOW-01`: przykład z podglądu sprawdza pokazany spot, a nie tę samą stację na innym paśmie.
#[test]
fn v160_1d1_c_low_01_an_example_checks_the_spot_it_shows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    let node = node(&mut app);
    only_rule(
        &mut app,
        AlertConditions {
            bands: vec!["20m".to_string()],
            ..calls(&["DL*"])
        },
    );
    let spots = [
        heard("DL9A", 14_010.0, "CW"),
        heard("DL9AB", 14_020.0, "CW"),
        heard("DL9A", 7_010.0, "CW"),
        heard("DL9AB", 7_020.0, "CW"),
    ];
    send(&mut app, &node, &spots);
    click(&ctx, &mut app, body, "DL9A 20m");
    let result = |app: &mut SpLogApp| {
        let texts = settle(&ctx, app, body).label_texts();
        let mut texts = texts.into_iter().filter(|text| text.contains(" kHz"));
        texts.next().unwrap_or_default()
    };
    assert_eq!(
        result(&mut app),
        "The rule matches: DL9A · 20m · 14010.0 kHz"
    );
    // Wpisany znak nie ma pasma: liczy się najnowszy spot stacji.
    click(&ctx, &mut app, body, en(key::ALERTS_PREVIEW_CHECK));
    let _ = frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("B".to_string())],
        body,
    );
    assert_eq!(
        result(&mut app),
        "The rule does not match: DL9AB · 40m · 7020.0 kHz"
    );
}
