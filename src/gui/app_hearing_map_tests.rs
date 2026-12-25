// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mapa słyszalności (`v1.6.0` #3, `3B`): odbiorcy na obu mapach i w oknie listy, tabela
//! kierunków i liczenie tylko po zmianie.

use super::hearing::{psk, reports, skimmer_line};
use super::map::{filled, map_view, shown_palette, texts};
use super::spot_alerts::{node, now, send};
use super::spot_status::status_app;
use super::*;
use crate::core::feed::FeedClock;
use crate::core::feed::testing::ManualClock;
use crate::core::hearing::map::SECTOR_NAMES;
use crate::core::hearing::{Heard, HeardSet, HeardWindow};
use crate::core::i18n::{Language, Msg, key};
use crate::core::station::MapKind;
use crate::gui::a11y::audit::capture as capture_tree;
use crate::gui::theme::ColorExt;
use eframe::egui::accesskit::Role;

fn list_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::hearing_view::render(app, ui);
}

/// Program, który słucha zgłoszeń SP6INA; zegar stoi na prawdziwym czasie.
fn listening(dir: &std::path::Path) -> (Box<SpLogApp>, std::sync::Arc<ManualClock>) {
    let clock = ManualClock::at(now());
    let mut app = status_app(dir);
    app.feeds.clock = clock.clone();
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    app.config.data_sources.psk_reception = true;
    app.config.world_map.heard = true;
    app.poll_hearing();
    (app, clock)
}

fn accept(app: &mut SpLogApp, heard: Vec<Heard>) {
    let at = app.feeds.clock.now().unix;
    app.accept_reports(reports("SP6INA", heard), at);
}

/// Środki znaków odbiorców w kolorze pasma.
fn marks_in(shapes: &[egui::epaint::ClippedShape], band: &str) -> usize {
    let color = shown_palette().band_color(band);
    filled(shapes, color).len()
}

/// Nowe zgłoszenie pojawia się samo na mapie prostokątnej, azymutalnej i w oknie listy;
/// wyłączona warstwa niczego nie rysuje na mapie świata.
#[test]
fn v160_3b_a_new_report_appears_on_both_maps_and_in_the_list_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = listening(dir.path());
    let views: [(&str, V150View); 2] = [("map", map_view), ("list", list_view)];
    for kind in [MapKind::World, MapKind::Azimuthal] {
        app.config.world_map.view = kind;
        for (name, view) in views {
            app.hearing.set = HeardSet::default();
            app.hearing.rows_key = None;
            let ctx = egui::Context::default();
            let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| view(app, ui);
            s17g_warm_up(&ctx, &mut app, &mut draw);
            let before = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
            accept(&mut app, vec![psk("G4TST", "SP6INA", "IO91")]);
            s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
            let after = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
            let (before, after) = (marks_in(&before, "20m"), marks_in(&after, "20m"));
            assert!(after > before, "{kind:?} {name}: {before} -> {after}");
        }
        app.config.world_map.heard = false;
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut map_view);
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        assert_eq!(marks_in(&shapes, "20m"), 0, "{kind:?}: the layer is off");
        app.config.world_map.heard = true;
    }
}

/// Skimmer bez lokatora stoi w środku kraju z „ok.”, a nieznany prefiks jest na liście, nie na
/// mapie, i program mówi, ilu takich odbiorców jest. Opis mapy i kontrolki w każdym języku.
#[test]
fn v160_3b_a_skimmer_is_approximate_and_an_unknown_prefix_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = listening(dir.path());
    let node = node(&mut app);
    let spots = [
        skimmer_line("DL8TST", "SP6INA", 12),
        skimmer_line("1X1TST", "SP6INA", 9),
    ];
    send(&mut app, &node, &spots);
    accept(&mut app, vec![psk("G4TST", "SP6INA", "IO91")]);
    app.refresh_hearing_rows();
    assert_eq!((app.hearing.rows.len(), app.hearing.lost), (3, 1));
    let marks = &app.hearing.marks;
    assert_eq!(marks.iter().filter(|mark| mark.approximate).count(), 1);
    assert_eq!(marks.iter().filter(|mark| !mark.approximate).count(), 1);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut list_view);
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut list_view);
        let shown = texts(&shapes);
        let lost = Msg::new(key::HEARING_LOST).arg("n", 1).text(lang);
        for text in [lost.as_str(), "1X1TST", "DL8TST"] {
            assert!(shown.iter().any(|t| t == text), "{lang:?} {text}");
        }
        let row = app.hearing.rows.iter().find(|row| row.is_approximate());
        let azimuth = format!("{:.0}°", row.unwrap().azimuth_deg.unwrap());
        let about = Msg::new(key::HEARING_ABOUT).arg("value", azimuth);
        assert!(shown.contains(&about.text(lang)), "{lang:?}: about");
        for view in [list_view as V150View, map_view] {
            let ctx = egui::Context::default();
            let mut tree = None;
            for _ in 0..2 {
                tree = Some(capture_tree(&ctx, Vec::new(), |ui| view(&mut app, ui)));
            }
            let tree = tree.unwrap();
            assert_eq!(tree.unnamed_controls().len(), 0, "{lang:?}");
            let images = tree.names_with_role(Role::Image);
            assert!(!images.is_empty(), "{lang:?}: the map has a summary");
        }
    }
}

/// Kierunek zaznaczony w tabeli jest podświetlony na mapie listy i na mapie świata; drugi klik
/// go odznacza.
#[test]
fn v160_3b_a_direction_of_the_table_is_highlighted_on_the_maps() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = listening(dir.path());
    accept(&mut app, vec![psk("G4TST", "SP6INA", "IO91")]);
    app.refresh_hearing_rows();
    let sector = app.hearing.directions[0].sector;
    let fill = shown_palette().warning.alpha(28);
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut list_view);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut list_view);
    assert_eq!(filled(&shapes, fill).len(), 0, "nothing is chosen");
    let row = format!("{} {}°", SECTOR_NAMES[sector], sector * 45);
    s17g_click_text(&ctx, &mut app, &row, 0, &mut list_view);
    assert_eq!(app.hearing.sector, Some(sector));
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut list_view);
    assert!(!filled(&shapes, fill).is_empty(), "the map of the list");
    for kind in [MapKind::World, MapKind::Azimuthal] {
        app.config.world_map.view = kind;
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut map_view);
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        assert!(!filled(&shapes, fill).is_empty(), "{kind:?}");
    }
    s17g_click_text(&ctx, &mut app, &row, 0, &mut list_view);
    assert_eq!(app.hearing.sector, None);

    // Wskazanie kursorem działa tylko, dopóki tabela jest na ekranie.
    app.hearing.hovered_sector = Some((sector, 0));
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut map_view);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
    assert_eq!(filled(&shapes, fill).len(), 0, "the table is closed");
}

/// Klatki bez zmian nic nie liczą; zmiana filtra, lokatora, znaku i okna czasu liczy raz.
#[test]
fn v160_3b_a_change_is_counted_once_and_unchanged_frames_never() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = listening(dir.path());
    accept(&mut app, vec![psk("G4TST", "SP6INA", "IO91")]);
    let ctx = egui::Context::default();
    let mut both = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        list_view(app, ui);
        map_view(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut both);
    let builds = |app: &SpLogApp| {
        let (list, world) = (&app.hearing.map, &app.world_map);
        [
            app.hearing.version,
            list.heard_places.builds,
            list.heard_shapes.builds,
            world.heard_places.builds,
            world.heard_shapes.builds,
        ]
    };
    let mut before = builds(&app);
    let mut frames = |app: &mut SpLogApp, expected: u64, what: &str| {
        for _ in 0..4 {
            s17g_frame(&ctx, app, Vec::new(), &mut both);
        }
        let after = builds(app);
        for (after, before) in after.iter().zip(before) {
            assert_eq!(after - before, expected, "{what}: {after:?}");
        }
        before = after;
    };
    frames(&mut app, 0, "unchanged frames");
    app.hearing.view.window = HeardWindow::Hour;
    frames(&mut app, 1, "the time window");
    app.config.station.gridsquare = "KO02".to_string();
    app.refresh_hearing_rows();
    assert!(app.hearing.rows[0].azimuth_deg.is_some());
    let west = app.hearing.rows[0].distance_km;
    frames(&mut app, 1, "the locator");
    assert_eq!(app.hearing.rows[0].distance_km, west);
    app.hearing.view.mode = Some("CW".to_string());
    frames(&mut app, 1, "the filter");
    let minute: i64 = 60 - clock.now().unix.rem_euclid(60);
    clock.advance(minute.unsigned_abs());
    frames(&mut app, 1, "a minute");
    app.config.station.callsign = "SP9NEW".to_string();
    app.poll_hearing();
    app.refresh_hearing_rows();
    assert_eq!((app.hearing.rows.len(), app.hearing.marks.len()), (0, 0));
}
