// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Źródła danych” (`v1.6.0` #3, `3A`).

use super::spot_status::status_app;
use super::*;
use crate::cloud::noaa::NoaaFile;
use crate::cloud::psk_reporter::PSK_QUERY;
use crate::core::data_sources::DataSource;
use crate::core::feed::gate::Failure;
use crate::core::feed::testing::ManualClock;
use crate::core::feed::{FeedClock, FeedError};
use crate::core::i18n::{Language, Msg, key, tr};

const NOW: i64 = 1_798_177_680;

fn draw(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::data_sources_view::render_body(app, ui);
}

fn sources_app(dir: &std::path::Path) -> (Box<SpLogApp>, Arc<ManualClock>) {
    let mut app = status_app(dir);
    let clock = ManualClock::at(NOW);
    app.feeds.clock = clock.clone();
    app.config.station.callsign = "SP0ZZZ".to_string();
    (app, clock)
}

fn count(app: &mut SpLogApp, text: &str) -> usize {
    let ctx = egui::Context::default();
    let mut view = draw as fn(&mut SpLogApp, &mut egui::Ui);
    s17g_warm_up(&ctx, app, &mut view);
    let shapes = s17g_frame(&ctx, app, Vec::new(), &mut view);
    s17g_text_rects(&shapes, text).len()
}

/// Okno w każdym języku wymienia wszystkie źródła i mówi, co wychodzi; kontrolki mają nazwy.
#[test]
fn v160_3a_every_background_source_is_listed_with_what_goes_out() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = sources_app(dir.path());
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let view: V150View = |app, ui| draw(app, ui);
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
        assert_eq!(tree.unnamed_controls().len(), 0, "{lang:?}");
        assert_eq!(
            count(&mut app, tr(key::DATA_SOURCES_ON, lang)),
            1,
            "{lang:?}"
        );
        assert_eq!(
            count(&mut app, tr(key::DATA_SOURCES_OFF, lang)),
            6,
            "{lang:?}"
        );
        assert_eq!(count(&mut app, tr(key::DATA_SOURCES_OUT_NOTHING, lang)), 3);
        let call = Msg::new(key::DATA_SOURCES_OUT_CALL).arg("call", "SP0ZZZ");
        assert_eq!(count(&mut app, &call.text(lang)), 1, "{lang:?}");
        let sota = tr(key::CLUSTER_AWARD_SOTA_RETIRED, lang);
        assert_eq!(count(&mut app, sota), 1, "{lang:?}");
    }
}

/// Ostatni odczyt, następne zapytanie i błąd pochodzą ze wspólnego ogranicznika.
#[test]
fn v160_3a_a_source_shows_its_last_read_next_query_and_error() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = sources_app(dir.path());
    let fresh = app.source_state(DataSource::Noaa);
    assert_eq!((fresh.on, fresh.last_success), (true, None));
    let spec = NoaaFile::Flux.spec();
    let gate = Arc::clone(&app.feeds.gate);
    let permit = gate.begin(&spec, 0, clock.now(), |_| 0).unwrap();
    permit.finish(Ok(()), clock.now());
    clock.advance(600);
    let state = app.source_state(DataSource::Noaa);
    assert_eq!((state.last_success, state.error), (Some(NOW), None));

    app.config.data_sources.psk_reception = true;
    let permit = gate.begin(&PSK_QUERY, 0, clock.now(), |_| 0).unwrap();
    permit.finish(Err(Failure::from(FeedError::Status(503))), clock.now());
    let state = app.source_state(DataSource::PskReception);
    assert_eq!(state.last_success, None);
    assert!(state.next_secs.is_some_and(|secs| secs >= 300));
    let lang = app.gui.appearance.language;
    let why = FeedError::Status(503).msg().text(lang);
    assert_eq!(state.error.as_deref(), Some(why.as_str()));
    let shown = Msg::new(key::DATA_SOURCES_LAST_ERROR).arg("error", why);
    assert_eq!(count(&mut app, &shown.text(lang)), 1);
    // Wyłączone źródło nie zapowiada zapytania, a ostatni błąd zostaje widoczny.
    app.config.data_sources.psk_reception = false;
    let state = app.source_state(DataSource::PskReception);
    assert_eq!(state.next_secs, None);
}

/// Przycisk wyłącza wszystko naraz i zapisuje ustawienia; kolejka wysyłki znika.
#[test]
fn v160_3a_the_button_turns_all_queries_off() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = sources_app(dir.path());
    for source in DataSource::ALL {
        if let Some(switch) = source.switch(&mut app.config) {
            *switch = true;
        }
    }
    app.config.data_sources.psk_send.enabled = true;
    let lang = app.gui.appearance.language;
    assert_eq!(count(&mut app, tr(key::DATA_SOURCES_ON, lang)), 5);
    let ctx = egui::Context::default();
    let mut view = draw as fn(&mut SpLogApp, &mut egui::Ui);
    s17g_warm_up(&ctx, &mut app, &mut view);
    let button = tr(key::DATA_SOURCES_TURN_OFF, lang);
    s17g_click_text(&ctx, &mut app, button, 0, &mut view);
    for source in DataSource::ALL {
        assert!(!app.source_state(source).on, "{source:?}");
    }
    assert!(app.hearing.query.is_none() && app.solar.feed.is_none());
    assert_eq!(app.hearing.sending.outbox.len(), 0);
}

/// Ustawienia z wersji bez źródeł danych wczytują się w całości, a reguły alertów działają jak
/// dotąd; nowe pola dostają wartości domyślne, a stary przełącznik nie jest zgodą.
#[test]
fn v160_3a_older_settings_lose_nothing_and_keep_the_alert_rules() {
    use crate::core::spot_alert::SpotAlertSettings;
    use crate::core::station::AppConfig;
    let rule = |id: u32, source: &str| {
        serde_json::json!({
            "id": id, "name": format!("rule {id}"), "enabled": true,
            "when": { "needs": ["atno"], "sources": [source] },
            "action": { "sound": "low" },
        })
    };
    let rules = serde_json::json!({ "rules": [rule(1, "rbn"), rule(2, "pota")], "max_toasts": 7 });
    let read_rules: SpotAlertSettings = serde_json::from_value(rules).unwrap();
    assert_eq!((read_rules.problem(0), read_rules.problem(1)), (None, None));

    let mut before = AppConfig::default();
    before.station.callsign = "SP0ZZZ".to_string();
    before.cluster_spots.pota_spots = true;
    before.cluster_spots.award_poll_secs = 240;
    before.notifications.spot_alerts = false;
    before.spot_alerts = read_rules;
    let mut old = serde_json::to_value(&before).unwrap();
    old.as_object_mut().unwrap().remove("data_sources");
    old["cluster_spots"]
        .as_object_mut()
        .unwrap()
        .remove("wwff_spots");
    old["notifications"]
        .as_object_mut()
        .unwrap()
        .remove("space_weather");
    old["psk_reporter_enabled"] = true.into();
    let read: AppConfig = serde_json::from_value(old).unwrap();
    assert_eq!(
        serde_json::to_value(&read).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    assert_eq!(read.spot_alerts.active().count(), 2);
    let on = DataSource::ALL.into_iter().filter(|s| s.is_on(&read));
    assert_eq!(on.collect::<Vec<_>>(), [DataSource::Noaa, DataSource::Pota]);
}
