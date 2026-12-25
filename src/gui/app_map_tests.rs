// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mapa świata (`v1.6.0` #3, `3B`): stacja bez lokatora, wiązka po powierzchni Ziemi i kompas
//! nad spotem.

use super::*;
use crate::cat::rotor::RotorState;
use crate::cat::test_support::counting_runtime;
use crate::core::geo::{Coordinates, calculate_bearing_deg, calculate_distance_km};
use crate::core::i18n::{Language, key, tr};
use crate::gui::theme::ThemeExt;

fn map_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::world_map::render_world_map_content(app, ui);
}

fn draw(app: &mut SpLogApp) -> Vec<egui::epaint::ClippedShape> {
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, app, &mut map_view);
    s17g_frame(&ctx, app, Vec::new(), &mut map_view)
}

fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_text_shapes(&clipped.shape, &mut out);
    }
    out.into_iter().map(|(text, _)| text).collect()
}

/// Wierzchołki wypełnione kolorem `color`: z wielokątów i z siatek.
fn filled(shapes: &[egui::epaint::ClippedShape], color: egui::Color32) -> Vec<egui::Pos2> {
    fn walk(shape: &egui::Shape, color: egui::Color32, out: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Path(path) if path.fill == color => out.extend(&path.points),
            egui::Shape::Mesh(mesh) => {
                let vertices = mesh.indices.iter().map(|i| &mesh.vertices[*i as usize]);
                out.extend(vertices.filter(|v| v.color == color).map(|v| v.pos));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, color, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, color, &mut out);
    }
    out
}

fn beam_fill() -> egui::Color32 {
    let ctx = egui::Context::default();
    let mut color = egui::Color32::TRANSPARENT;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        color = ui.palette().map.beam_fill;
    });
    output.textures_delta.clear();
    color
}

/// Program z rotorem ustawionym na `azimuth` i stacją w `grid`.
fn station(grid: &str, azimuth: f32) -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = grid.to_string();
    app.cat.rotor_state = RotorState {
        connected: true,
        azimuth_deg: azimuth,
        ..RotorState::default()
    };
    app
}

/// Bez lokatora program nie wymyśla położenia stacji: nie ma jej, wiązki, trasy ani dnia
/// „u mnie”, a informacja prowadzi do ustawień stacji.
#[test]
fn v160_3b_without_a_locator_nothing_is_drawn_from_an_invented_place() {
    let fill = beam_fill();
    for grid in ["", "JO", "not a grid"] {
        let mut app = station(grid, 90.0);
        app.entry.callsign = "JA1XX".to_string();
        app.entry.grid = "PM95".to_string();
        app.entry.active_bearing_deg = 41.0;
        let shapes = draw(&mut app);
        let shown = texts(&shapes);
        let has = |text: &str| shown.iter().any(|t| t.contains(text));
        assert!(!has("SP6INA"), "{grid:?}: the station is on the map");
        assert_eq!(filled(&shapes, fill), [], "{grid:?}: a beam");
        for text in [key::MAP_DAY, key::MAP_NIGHT, key::MAP_MY_IN_GRAYLINE] {
            assert!(!has(tr(text, Language::En)), "{grid:?}: {shown:?}");
        }
        assert!(!has("41"), "{grid:?}: a bearing from nowhere: {shown:?}");
        assert!(has("JA1XX"), "the other station has a locator");
        assert!(has(tr(key::MAP_NO_LOCATOR, Language::En)));

        let ctx = egui::Context::default();
        let settings = tr(key::WIZARD_SETUP_STATION, Language::En);
        app.gui.chrome.wizard_tab = 3;
        s17g_click_text(&ctx, &mut app, settings, 0, &mut map_view);
        assert!(app.gui.chrome.show_welcome_wizard);
        assert_eq!(app.gui.chrome.wizard_tab, 0);
    }
    let mut app = station("JO81", 90.0);
    let shapes = draw(&mut app);
    assert!(texts(&shapes).iter().any(|t| t == "SP6INA (JO81)"));
    assert_ne!(filled(&shapes, fill), [], "the beam");
    assert!(!texts(&shapes).contains(&tr(key::MAP_NO_LOCATOR, Language::En).to_string()));
}

/// Mapa prostokątna nie zachowuje kątów, więc każdy punkt wiązki musi leżeć w jej kierunku
/// liczonym po powierzchni Ziemi, także na północy i przy ±180°.
#[test]
fn v160_3b_the_beam_on_the_flat_map_follows_the_surface_of_the_earth() {
    let fill = beam_fill();
    for (grid, home) in [
        ("JO81", Coordinates::new(51.5, 17.0)),
        ("KP94", Coordinates::new(64.5, 39.0)),
        ("RE78", Coordinates::new(-41.5, 175.0)),
    ] {
        for azimuth in [40.0_f32, 90.0, 300.0] {
            let mut app = station(grid, azimuth);
            let shapes = draw(&mut app);
            let map = app.world_map.last_map_rect.expect("map");
            let mut far = 0.0_f64;
            let points = filled(&shapes, fill);
            assert_ne!(points, [], "{grid} {azimuth}°");
            for pos in points {
                let x = f64::from((pos.x - map.left()) / map.width());
                let y = f64::from((pos.y - map.top()) / map.height());
                let lon = (x * 360.0).rem_euclid(360.0) - 180.0;
                let point = Coordinates::new(90.0 - y * 180.0, lon);
                let km = calculate_distance_km(home, point);
                far = far.max(km);
                if km < 300.0 || point.latitude.abs() > 88.0 {
                    continue;
                }
                let turn = calculate_bearing_deg(home, point) - f64::from(azimuth);
                let off = (turn + 540.0).rem_euclid(360.0) - 180.0;
                assert!(
                    off.abs() < 26.0,
                    "{grid} {azimuth}°: {off:.0}° off at {km:.0} km"
                );
            }
            assert!(far > 4000.0, "{grid} {azimuth}°: {far:.0} km");
        }
    }
}

/// Jeden klik ma jeden skutek: kompas zasłania spot, więc obraca antenę i nie stroi radia.
#[tokio::test]
async fn v160_3b_a_click_on_the_compass_does_not_tune_to_the_spot_below() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let rotctld = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (runtime, _rig, log) = counting_runtime(true).await;
    let mut app = station("JO81", 10.0);
    app.cat.runtime = runtime;
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = rotctld.local_addr().unwrap().port();
    app.world_map.show_compass = true;
    let _ = draw(&mut app);
    let (canvas, map) = (app.world_map.last_canvas, app.world_map.last_map_rect);
    let (canvas, map) = (canvas.expect("canvas"), map.expect("map"));
    // Punkt na wschód od środka tarczy (promień 48, odstęp 8).
    let pos = canvas.right_top() + egui::vec2(-56.0 + 20.0, 56.0);
    let share = (pos - map.min) / map.size();
    let mut spot = s9_spot("JA1XX", 14_010.0, "CW");
    spot.coords = Some([
        90.0 - f64::from(share.y) * 180.0,
        f64::from(share.x) * 360.0 - 180.0,
    ]);
    app.cluster.spots.replace_all(vec![spot]);

    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut map_view);
    for event in [
        egui::Event::PointerMoved(pos),
        s17g_pointer(pos, true),
        s17g_pointer(pos, false),
    ] {
        s17g_frame(&ctx, &mut app, vec![event], &mut map_view);
    }
    let wait = std::time::Duration::from_secs(5);
    let (stream, _) = tokio::time::timeout(wait, rotctld.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    stream.get_mut().write_all(b"RPRT 0\n").await.unwrap();
    assert_eq!(line, "P 90.0 0.0\n");
    drop(app.cat.runtime.hub().lock().await);
    assert!(log.lock().unwrap().is_empty(), "the radio got a command");
    assert_eq!(app.entry.callsign, "", "the form is untouched");
}
