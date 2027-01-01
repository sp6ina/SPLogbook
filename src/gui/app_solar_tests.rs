// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pogoda kosmiczna na ekranie (`v1.6.0` #3, `3A`).

use super::spot_alerts::toasts;
use super::spot_status::status_app;
use super::*;
use crate::cloud::noaa::NoaaState;
use crate::core::i18n::{Language, key, tr};
use crate::core::space_weather::events::SpaceEvent;
use crate::core::space_weather::wwv::WwvReport;
use crate::core::space_weather::{Kp, Reading, SpaceWeather, parse};
use crate::gui::solar_panel::render_solar_body;
use crate::media::sounds::{Chime, played};
use std::sync::Arc;

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn weather(sfi: u32, k_index: u8, at: i64) -> SpaceWeather {
    let kp = Kp {
        estimated: f64::from(k_index),
        index: k_index,
    };
    SpaceWeather {
        flux: Some(Reading::noaa(f64::from(sfi), at)),
        kp: Some(Reading::noaa(kp, at)),
        ..SpaceWeather::default()
    }
}

pub(super) fn give(app: &mut SpLogApp, sfi: u32, k_index: u8) {
    app.solar.weather = Arc::new(weather(sfi, k_index, now()));
}

fn openings() -> usize {
    let sounds = played::take();
    sounds.iter().filter(|c| **c == Chime::BandOpened).count()
}

fn station(dir: &std::path::Path) -> Box<SpLogApp> {
    let mut app = status_app(dir);
    app.config.station.gridsquare = "JO81".to_string();
    let _ = openings();
    app
}

/// Dzień letni nad Europą, żeby pasma na pewno zmieniały stan między K = 9 a K = 0.
const NOON: i64 = 1_782_043_200; // 2026-06-21 12:00 UTC

/// Wpisanie albo skasowanie lokatora korespondenta zmienia pytanie, a nie warunki.
#[test]
fn v160_3a_a_correspondent_locator_never_announces_an_opening() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    // Stały czas: prawdziwy zegar mógłby trafić w tych 12 minutach na zmianę warunków.
    app.solar.weather = Arc::new(weather(180, 1, NOON));
    // Obserwacja jest co minutę, więc każdy lokator dostaje własną minutę.
    let grids = [
        "RE78", "", "GG66", "", "BL11", "", "QF56", "", "JO90", "PM95", "KG33", "",
    ];
    // Kwadrans, w którym warunki się nie zmieniają: bez lokatorów też nie ma otwarć.
    let quiet = (NOON..).step_by(900).find(|start| {
        app.solar.band_watch.reset();
        let minutes = (*start..).step_by(60).take(grids.len());
        minutes.for_each(|at| app.watch_band_openings(at));
        openings() == 0
    });
    app.solar.band_watch.reset();
    for (at, grid) in (quiet.unwrap()..).step_by(60).zip(grids) {
        app.entry.grid = grid.to_string();
        let _ = app.solar_band_outlooks_at(at);
        app.watch_band_openings(at);
        assert_eq!(openings(), 0, "after the locator {grid:?}");
    }
}

/// Otwarcie ogłasza pętla zdarzeń, bez rysowania panelu; pierwsze dane i dane po przerwie
/// tylko ustalają punkt odniesienia.
#[test]
fn v160_3a_openings_need_a_change_not_first_or_returning_data() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    let step = |app: &mut SpLogApp, minute: i64, k_index: Option<u8>| {
        let at = NOON + minute * 60;
        app.solar.weather = Arc::new(match k_index {
            Some(k_index) => weather(150, k_index, at),
            None => SpaceWeather::default(),
        });
        app.watch_band_openings(at);
        openings()
    };
    assert_eq!(step(&mut app, 0, Some(0)), 0, "first data");
    assert_eq!(step(&mut app, 1, Some(9)), 0, "bands close");
    assert_eq!(step(&mut app, 2, Some(0)), 1, "bands open");
    assert_eq!(step(&mut app, 3, Some(0)), 0);
    assert_eq!(step(&mut app, 4, Some(9)), 0);
    assert_eq!(step(&mut app, 5, None), 0, "data lost");
    assert_eq!(step(&mut app, 6, Some(0)), 0, "data back");
    assert_eq!(step(&mut app, 7, Some(9)), 0);
    assert_eq!(step(&mut app, 500, Some(0)), 0, "the computer slept");
    assert_eq!(step(&mut app, 501, Some(9)), 0);
    app.config.station.gridsquare = "JO90".to_string();
    assert_eq!(step(&mut app, 502, Some(0)), 0, "another station locator");
}

/// Zmiana źródła (NOAA → klaster) to inna liczba, a nie zmiana warunków.
#[test]
fn v160_3a_a_change_of_source_is_not_an_opening() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    app.solar.weather = Arc::new(weather(150, 9, NOON));
    app.watch_band_openings(NOON);
    app.solar.weather = Arc::default();
    app.solar.set_wwv(WwvReport {
        at: NOON,
        sfi: 150,
        a: 4,
        k: 0,
    });
    app.watch_band_openings(NOON + 60);
    assert_eq!(openings(), 0);
    assert_ne!(app.solar.propagation_history.records.len(), 0);
}

#[test]
fn v160_3a_no_forecast_without_current_indices_and_the_reason_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    let gap = |app: &SpLogApp| app.forecast_gap().map(|key| tr(key, Language::En));
    assert_eq!(gap(&app), Some(tr(key::SOLAR_GAP_BOTH, Language::En)));
    assert_eq!(app.solar_band_outlooks().len(), 0);

    let fresh = weather(150, 2, now());
    app.solar.weather = Arc::new(SpaceWeather {
        kp: None,
        ..fresh.clone()
    });
    assert_eq!(gap(&app), Some(tr(key::SOLAR_GAP_KP, Language::En)));
    assert_eq!(app.solar.status_bar_text(), "🌞 SFI 150 | K —");
    app.solar.weather = Arc::new(SpaceWeather {
        flux: Some(Reading::noaa(150.0, now() - 3 * 86_400)),
        ..fresh.clone()
    });
    assert_eq!(gap(&app), Some(tr(key::SOLAR_GAP_FLUX, Language::En)));
    assert_eq!(app.solar_band_outlooks().len(), 0);
    app.solar.weather = Arc::new(fresh);
    assert_eq!(gap(&app), None);
    assert_ne!(app.solar_band_outlooks().len(), 0);
    app.config.station.gridsquare = String::new();
    assert_eq!(gap(&app), Some(tr(key::SOLAR_NEED_LOCATOR, Language::En)));
}

fn panel_text(app: &mut SpLogApp) -> String {
    let ctx = egui::Context::default();
    app.configure_egui(&ctx);
    ctx.enable_accesskit();
    let mut names = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 2000.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| render_solar_body(app, ui));
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.unwrap();
        names = update
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()).map(str::to_string))
            .collect();
    }
    names.join("\n")
}

/// Panel na prawdziwych próbkach NOAA: czas, źródło, wiek, skale i wykresy także dla czytnika.
#[test]
fn v160_3a_the_panel_shows_value_time_source_and_age() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    app.gui.appearance.language = Language::En;
    let empty = panel_text(&mut app);
    assert!(empty.contains(tr(key::SOLAR_NO_DATA, Language::En)));
    assert!(empty.contains(tr(key::SOLAR_GAP_BOTH, Language::En)));

    let mut sample = weather(150, 2, now());
    sample.flux = Some(Reading::noaa(92.0, now() - 3 * 86_400));
    sample.kp_periods = parse::kp_periods(include_bytes!(
        "../../tests/fixtures/noaa/planetary_k_index_forecast.json"
    ))
    .unwrap()
    .value;
    sample.daily_solar = parse::daily_solar(include_bytes!(
        "../../tests/fixtures/noaa/daily_solar_indices.txt"
    ))
    .unwrap()
    .value;
    let scales = parse::scales(include_bytes!("../../tests/fixtures/noaa/scales.json")).unwrap();
    let mut storm = scales.now;
    (storm.at, storm.value.g) = (now(), Some(2));
    sample.scales = Some(storm);
    let mut fresh = sample.clone();
    app.solar.set_noaa(NoaaState {
        weather: Arc::new(sample),
        ..NoaaState::default()
    });
    let text = panel_text(&mut app);
    for expected in [
        "92",
        "outdated, 3 days ago",
        "NOAA SWPC",
        "G2: geomagnetic storm: worse conditions at higher latitudes",
        "R0: no radio blackout",
        "Highest measured: 5.67 (2026-12-24 18:00 UTC). Highest in the forecast: 3.67",
        "SFI: 82 to 137, latest 92 (2026-12-24)",
        "■ measured · ◧ preliminary · □ forecast",
        tr(key::SOLAR_GAP_FLUX, Language::En),
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    // Dane dobowe z pliku starzeją się z każdym dniem. Tu kończą się dzisiaj, żeby
    // nieaktualne było tylko SFI.
    let today = jiff::tz::Offset::UTC.to_datetime(jiff::Timestamp::now());
    let age = today.date() - fresh.daily_solar.last().unwrap().date;
    for day in &mut fresh.daily_solar {
        day.date = day.date.checked_add(age).unwrap();
    }
    app.solar.set_noaa(NoaaState {
        weather: Arc::new(fresh),
        ..NoaaState::default()
    });
    // WWV z klastra zastępuje nieaktualne SFI i jest podpisane.
    app.solar.set_wwv(WwvReport {
        at: now(),
        sfi: 97,
        a: 4,
        k: 1,
    });
    let text = panel_text(&mut app);
    assert!(text.contains("97") && text.contains("WWV via cluster"));
    assert!(!text.contains("outdated"), "{text}");
}

#[test]
fn v160_3a_storm_messages_have_their_own_switch() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    app.gui.appearance.language = Language::En;
    app.config.notifications.space_weather = false;
    app.announce_space_event(SpaceEvent::Storm(2));
    assert_eq!(toasts(&app).len(), 0);
    app.config.notifications.space_weather = true;
    app.announce_space_event(SpaceEvent::Storm(2));
    app.announce_space_event(SpaceEvent::Blackout(1));
    let shown = toasts(&app);
    assert!(
        shown[0].starts_with("NOAA G2: geomagnetic storm"),
        "{shown:?}"
    );
    assert!(
        shown[1].starts_with("NOAA R1: minor radio blackout"),
        "{shown:?}"
    );
}

/// Program w testach nie ma katalogu na zapytania, więc nie rusza żadne źródło; stare ustawienia
/// włączają NOAA, bo nic o operatorze tam nie idzie.
#[test]
fn v160_3a_sources_start_only_with_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = station(dir.path());
    assert!(app.config.data_sources.noaa && !app.feeds.is_online());
    app.poll_space_weather();
    assert!(app.solar.feed.is_none());
    let old: AppConfig = serde_json::from_str("{}").unwrap();
    assert!(old.data_sources.noaa && old.notifications.space_weather);
}
