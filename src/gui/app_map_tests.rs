// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mapa świata (`v1.6.0` #3, `3B`): stacja bez lokatora, wiązka po powierzchni Ziemi i kompas
//! nad spotem.

use super::*;
use crate::cat::rotor::RotorState;
use crate::cat::test_support::counting_runtime;
use crate::core::feed::testing::ManualClock;
use crate::core::geo::{Coordinates, calculate_bearing_deg, calculate_distance_km};
use crate::core::i18n::{Language, key, tr};
use crate::core::map_projection::{Azimuthal, HALF_CIRCUMFERENCE_KM, MapProjection, Route};
use crate::core::station::{AppConfig, MapKind, WorldMapSettings};
use crate::gui::a11y::audit::{A11yTree, capture as capture_tree};
use crate::gui::map_layers::{NightPlane, route_texts};
use crate::gui::theme::{MapColors, Palette, ThemeExt};
use eframe::egui::accesskit::Role;

pub(super) fn map_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::world_map::render_world_map_content(app, ui);
}

fn draw(app: &mut SpLogApp) -> Vec<egui::epaint::ClippedShape> {
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, app, &mut map_view);
    s17g_frame(&ctx, app, Vec::new(), &mut map_view)
}

pub(super) fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_text_shapes(&clipped.shape, &mut out);
    }
    out.into_iter().map(|(text, _)| text).collect()
}

/// Wierzchołki wypełnione kolorem `color`: z wielokątów i z siatek.
pub(super) fn filled(
    shapes: &[egui::epaint::ClippedShape],
    color: egui::Color32,
) -> Vec<egui::Pos2> {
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

pub(super) fn shown_palette() -> Palette {
    let ctx = egui::Context::default();
    let mut palette = None;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        palette = Some(ui.palette());
    });
    output.textures_delta.clear();
    palette.expect("palette")
}

fn beam_fill() -> egui::Color32 {
    shown_palette().map.beam_fill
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

fn azimuthal(grid: &str) -> SpLogApp {
    let mut app = station(grid, 0.0);
    app.cat.rotor_state = RotorState::default();
    app.config.world_map.view = MapKind::Azimuthal;
    app
}

/// Kolor lądu albo oceanu, który widać w `pos`: ostatnia siatka tła, która przykrywa punkt.
fn ground(shapes: &[egui::epaint::ClippedShape], pos: egui::Pos2, map: MapColors) -> &'static str {
    let mut found = "ocean";
    for clipped in shapes {
        let egui::Shape::Mesh(mesh) = &clipped.shape else {
            continue;
        };
        let name = match mesh.vertices.first().map(|v| v.color) {
            Some(color) if color == map.land => "land",
            Some(color) if color == map.ocean => "ocean",
            _ => continue,
        };
        let inside = |triangle: &[u32; 3]| {
            let [a, b, c] = triangle.map(|i| mesh.vertices[i as usize].pos);
            let side = |p: egui::Pos2, q: egui::Pos2| (q - p).rot90().dot(pos - p);
            let sides = [side(a, b), side(b, c), side(c, a)];
            sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
        };
        if mesh.indices.as_chunks::<3>().0.iter().any(inside) {
            found = name;
        }
    }
    found
}

/// Lądy na mapie azymutalnej są tam, gdzie na Ziemi: ląd z antypodami w środku (Hiszpania
/// z Nowej Zelandii) nie zalewa tarczy ani nie znika.
#[test]
fn v160_3b_the_azimuthal_map_shows_land_and_sea_where_they_are() {
    let palette = shown_palette();
    let places = [
        ("land", "Warsaw", 52.2, 21.0),
        ("land", "Spain", 40.0, -4.0),
        ("land", "Sahara", 21.0, 10.0),
        ("land", "Brazil", -10.0, -55.0),
        ("land", "Siberia", 63.0, 100.0),
        ("land", "Australia", -24.0, 134.0),
        ("land", "Kansas", 39.0, -98.0),
        ("land", "Antarctica", -82.0, 60.0),
        ("land", "Greenland", 72.0, -40.0),
        ("ocean", "Pacific", 5.0, -140.0),
        ("ocean", "Atlantic", 40.0, -40.0),
        ("ocean", "Indian Ocean", -20.0, 80.0),
        ("ocean", "Tasman Sea", -38.0, 160.0),
        ("ocean", "North Pole", 89.0, 40.0),
        ("ocean", "Caspian Sea", 42.0, 51.0),
        ("ocean", "South Atlantic", -40.0, -20.0),
    ];
    // Polska, Nowa Zelandia, Hiszpania, równik, okolice obu biegunów i ±180°.
    for grid in [
        "JO81", "RE78", "IN80", "JJ00", "KR08", "JA00", "RH91", "AP05",
    ] {
        let mut app = azimuthal(grid);
        let shapes = draw(&mut app);
        let view = app.world_map.last_view.expect("view");
        assert!(matches!(view.projection, MapProjection::Azimuthal(_)));
        for (expected, name, lat, lon) in places {
            let pos = view.pos(Coordinates::new(lat, lon));
            let seen = ground(&shapes, pos, palette.map);
            assert_eq!(seen, expected, "{name} from {grid}");
        }
        let disc = view.bounds();
        for pos in filled(&shapes, palette.map.land) {
            let from_center = (pos - disc.center()).length();
            assert!(from_center <= disc.width() / 2.0 + 0.5, "{grid}: {pos:?}");
        }
    }
}

/// Kierunek na ekranie to azymut, a odległość od środka to odległość po Ziemi; obie drogi
/// mają azymut i odległość, które razem dają obwód Ziemi. Okręgi są w jednostce operatora.
#[test]
fn v160_3b_the_azimuthal_map_reads_as_bearing_and_distance() {
    let home = Coordinates::new(51.5, 17.0);
    for (unit, ring) in [("km", "5000 km"), ("mi", "3000 mi"), ("nmi", "2500 NM")] {
        let mut app = azimuthal("JO81");
        app.config.distance_unit = unit.to_string();
        app.entry.callsign = "ZL2XX".to_string();
        app.entry.grid = "RE78".to_string();
        let shapes = draw(&mut app);
        let view = app.world_map.last_view.expect("view");
        let dx = Coordinates::new(-41.5, 175.0);
        let route = Route::between(home, dx);
        let from_center = view.pos(dx) - view.bounds().center();
        let bearing = f64::from(from_center.x.atan2(-from_center.y).to_degrees());
        let off = (bearing - calculate_bearing_deg(home, dx) + 540.0).rem_euclid(360.0) - 180.0;
        assert!(off.abs() < 0.2, "{bearing}");
        let km = f64::from(from_center.length() * 2.0 / view.bounds().width());
        let km = km * HALF_CIRCUMFERENCE_KM;
        assert!((km - calculate_distance_km(home, dx)).abs() < 20.0, "{km}");

        let shown = texts(&shapes);
        let has = |text: &str| shown.iter().any(|t| t == text);
        for text in [ring, "0°", "30°", "330°", "Europe", "South America"] {
            assert!(has(text), "{unit}: {text} in {shown:?}");
        }
        let [short, long] = route_texts(&route, unit, Language::En);
        assert!(has(&short) && has(&long), "{short}, {long}: {shown:?}");
        let sum = route.short_km + route.long_km;
        assert!((sum - 2.0 * HALF_CIRCUMFERENCE_KM).abs() < 1e-6);
        let turn = (route.long_deg - route.short_deg).rem_euclid(360.0);
        assert!((turn - 180.0).abs() < 1e-6);
    }
    let mut app = station("JO81", 10.0);
    let shown = texts(&draw(&mut app));
    assert!(shown.iter().any(|t| t == "South America"), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "5000 km"), "rings on a flat map");
}

/// Widok wybiera się w pasku mapy i z palety, a program go pamięta; bez lokatora zostaje mapa
/// świata z wyjaśnieniem.
#[test]
fn v160_3b_the_map_view_is_switched_and_remembered() {
    let mut app = station("JO81", 10.0);
    let kind = |app: &SpLogApp| app.world_map.last_view.expect("view").projection;
    let _ = draw(&mut app);
    assert_eq!(kind(&app), MapProjection::World);
    let ctx = egui::Context::default();
    s17g_click_text(&ctx, &mut app, "Azimuthal", 0, &mut map_view);
    let _ = draw(&mut app);
    assert!(matches!(kind(&app), MapProjection::Azimuthal(_)));

    let command = |label| {
        let mut commands = crate::gui::command_palette::COMMANDS.iter();
        commands.find(|c| c.label_key == label).expect("command")
    };
    app.views.panel_world_map.visible = false;
    (command(key::CMD_MAP_VIEW).run)(&mut app);
    assert_eq!(app.config.world_map.view, MapKind::World);
    assert!(app.views.panel_world_map.visible);
    (command(key::CMD_MAP_VIEW).run)(&mut app);
    assert_eq!(app.config.world_map.view, MapKind::Azimuthal);

    let saved = serde_json::to_value(&app.config).unwrap();
    assert_eq!(saved["world_map"]["view"], "azimuthal");
    let loaded: AppConfig = serde_json::from_value(saved).unwrap();
    assert_eq!(loaded.world_map, app.config.world_map);

    app.config.station.gridsquare.clear();
    let shapes = draw(&mut app);
    assert_eq!(kind(&app), MapProjection::World);
    let why = tr(key::MAP_AZIMUTHAL_NO_LOCATOR, Language::En);
    assert!(texts(&shapes).iter().any(|t| t == why));
}

/// Stary plik ustawień nie ma mapy, a nowszy może mieć nieznany widok: reszta zostaje.
#[test]
fn v160_3b_old_and_newer_map_settings_load_without_loss() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value["cat_port"] = 4777.into();
    value.as_object_mut().unwrap().remove("world_map");
    let old: AppConfig = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(old.world_map, WorldMapSettings::default());
    assert_eq!(old.world_map.view, MapKind::World);
    assert_eq!(old.world_map.beam_width(), 50.0);
    value["world_map"] = serde_json::json!({"view": "globe", "beamwidth_deg": 900.0});
    let newer: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(newer.world_map.view, MapKind::World);
    assert_eq!(newer.world_map.beam_width(), 180.0);
    assert_eq!(newer.cat_port, 4777);
    for (width, shown) in [(f32::NAN, 50.0), (-3.0, 5.0), (72.0, 72.0)] {
        let settings = WorldMapSettings {
            beamwidth_deg: width,
            ..WorldMapSettings::default()
        };
        assert_eq!(settings.beam_width(), shown);
    }
}

/// Kierunek anteny z rotora i kierunek na korespondenta to dwa znaki o różnym kształcie i
/// podpisie. Bez rotora program nie rysuje kierunku anteny jako zmierzonego.
#[test]
fn v160_3b_the_antenna_and_the_other_station_have_different_marks() {
    let palette = shown_palette();
    let (fill, accent) = (palette.map.beam_fill, palette.accent);
    let triangle = |shapes: &[egui::epaint::ClippedShape]| {
        let pointer = |shape: &egui::Shape| match shape {
            egui::Shape::Path(path) => path.fill == accent && path.points.len() == 3,
            _ => false,
        };
        shapes.iter().filter(|s| pointer(&s.shape)).count()
    };
    let hollow = |shapes: &[egui::epaint::ClippedShape]| {
        let pointer = |shape: &egui::Shape| match shape {
            egui::Shape::Circle(c) => c.radius == 5.0 && c.fill == egui::Color32::TRANSPARENT,
            _ => false,
        };
        shapes.iter().filter(|s| pointer(&s.shape)).count()
    };
    for (kind, marks) in [(MapKind::World, 2), (MapKind::Azimuthal, 3)] {
        let mut app = station("JO81", 250.0);
        app.config.world_map.view = kind;
        app.entry.callsign = "JA1XX".to_string();
        app.entry.grid = "PM95".to_string();
        let shapes = draw(&mut app);
        let shown = texts(&shapes);
        let dx = "Other station: 45°";
        assert!(shown.iter().any(|t| t == "Antenna (rotator): 250°"));
        assert!(shown.iter().any(|t| t == dx), "{shown:?}");
        // Kompas, legenda i obwód mapy azymutalnej.
        assert_eq!((triangle(&shapes), hollow(&shapes)), (marks, marks));
        assert_ne!(filled(&shapes, fill), []);

        app.cat.rotor_state = RotorState::default();
        let shapes = draw(&mut app);
        let shown = texts(&shapes);
        assert!(!shown.iter().any(|t| t.starts_with("Antenna (")));
        assert!(shown.iter().any(|t| t == dx));
        assert_eq!((triangle(&shapes), hollow(&shapes)), (0, marks));
        assert_eq!(filled(&shapes, fill), [], "a beam nobody measured");
    }
}

/// Klik w puste miejsce otwiera kartę punktu i niczego nie obraca ani nie stroi; antenę
/// obracają dopiero jej przyciski, każdy na swój azymut.
#[tokio::test]
async fn v160_3b_a_click_on_an_empty_place_opens_a_card_and_turns_nothing() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    for kind in [MapKind::World, MapKind::Azimuthal] {
        let rotctld = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (runtime, _rig, log) = counting_runtime(true).await;
        let mut app = station("JO81", 10.0);
        app.cat.runtime = runtime;
        app.config.world_map.view = kind;
        app.config.rotor_host = "127.0.0.1".to_string();
        app.config.rotor_port = rotctld.local_addr().unwrap().port();
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut map_view);
        let view = app.world_map.last_view.expect("view");
        let place = Coordinates::new(-15.0, 20.0);
        let pos = view.pos(place);
        for event in [
            egui::Event::PointerMoved(pos),
            s17g_pointer(pos, true),
            s17g_pointer(pos, false),
        ] {
            s17g_frame(&ctx, &mut app, vec![event], &mut map_view);
        }
        let card = app.world_map.card.clone().expect("a card");
        assert!(calculate_distance_km(card.at, place) < 60.0, "{card:?}");
        let shown = texts(&s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view));
        let has = |text: &str| shown.iter().any(|t| t.starts_with(text));
        assert_eq!(card.locator.len(), 6);
        assert!(has(&card.locator), "{shown:?}");
        assert!(has("Country: ") && has("Short path: ") && has("Long path: "));
        assert!(has("It is "), "{shown:?}");

        // Klik w samą kartę nie przenosi punktu.
        s17g_click_text(&ctx, &mut app, "Point on the map", 0, &mut map_view);
        assert_eq!(app.world_map.card.as_ref().map(|c| c.at), Some(card.at));
        let early = std::time::Duration::from_millis(50);
        assert!(tokio::time::timeout(early, rotctld.accept()).await.is_err());
        drop(app.cat.runtime.hub().lock().await);
        assert!(log.lock().unwrap().is_empty(), "the radio got a command");
        assert_eq!(app.entry.callsign, "");

        let route = Route::between(Coordinates::new(51.5, 17.0), card.at);
        for (label, bearing) in [
            ("Turn to short path", route.short_deg),
            ("Turn to long path", route.long_deg),
        ] {
            let label = format!("{label} ({bearing:.0}°)");
            s17g_click_text(&ctx, &mut app, &label, 0, &mut map_view);
            let wait = std::time::Duration::from_secs(5);
            let accepted = tokio::time::timeout(wait, rotctld.accept()).await;
            let mut stream = tokio::io::BufReader::new(accepted.unwrap().unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            stream.get_mut().write_all(b"RPRT 0\n").await.unwrap();
            let sent: f64 = line.split(' ').nth(1).unwrap().parse().unwrap();
            assert!((sent - bearing).abs() < 0.11, "{label}: {line}");
        }
    }
}

/// Bez myszy: `Enter` na mapie i polecenie palety otwierają kartę, lokator się wpisuje, a mapa
/// mówi czytnikowi ekranu to, co pokazuje.
#[test]
fn v160_3b_the_map_works_from_the_keyboard_and_describes_itself() {
    let mut app = azimuthal("JO81");
    app.cat.rotor_state.azimuth_deg = 250.0;
    app.cat.rotor_state.connected = true;
    app.entry.callsign = "ZL2XX".to_string();
    app.entry.grid = "RE78".to_string();
    app.cluster
        .spots
        .replace_all(vec![s9_spot("JA1XX", 14_010.0, "CW")]);
    let ctx = egui::Context::default();
    let capture = |app: &mut SpLogApp, events| {
        let render = |ui: &mut egui::Ui| map_view(app, ui);
        capture_tree(&ctx, events, render)
    };
    let _ = capture(&mut app, Vec::new());
    let tree = capture(&mut app, Vec::new());
    let names: Vec<String> = [Role::Image, Role::Button, Role::SpinButton]
        .into_iter()
        .flat_map(|role| tree.names_with_role(role))
        .collect();
    let route = Route::between(Coordinates::new(51.5, 17.0), Coordinates::new(-41.5, 175.0));
    let [short, long] = route_texts(&route, "km", Language::En);
    let summary = names.iter().find(|name| name.starts_with("Map: Azimuthal"));
    let summary = summary.unwrap_or_else(|| panic!("{names:?}"));
    for part in [
        "spots: 1",
        "SP6INA (JO81)",
        &short,
        &long,
        "Antenna (rotator): 250°",
    ] {
        assert!(summary.contains(part), "{part}: {summary}");
    }
    for name in ["Zoom in", "Zoom out", "Antenna beam width"] {
        assert!(names.iter().any(|n| n == name), "{name}: {names:?}");
    }

    let canvas = summary.clone();
    let focused = |tree: &A11yTree| {
        let id = ctx.memory(egui::Memory::focused);
        id.map(|id| tree.name(id)).unwrap_or_default()
    };
    let mut reached = false;
    for _ in 0..40 {
        let tab = s17g_key_tap(egui::Key::Tab, egui::Modifiers::NONE);
        let _ = capture(&mut app, tab);
        let tree = capture(&mut app, Vec::new());
        if focused(&tree) == canvas {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the map");
    let enter = s17g_key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    let _ = capture(&mut app, enter);
    let card = app.world_map.card.clone().expect("a card");
    assert_eq!(card.locator, "RE78MM", "the other station first");
    let _ = capture(&mut app, Vec::new());
    let _ = capture(&mut app, Vec::new());
    let keys = [
        s17g_key_tap(egui::Key::A, egui::Modifiers::COMMAND),
        vec![egui::Event::Text("PM95".to_string())],
    ];
    let _ = capture(&mut app, keys.concat());
    let card = app.world_map.card.take().expect("the card stays");
    assert_eq!(card.locator, "PM95");
    assert!(calculate_distance_km(card.at, Coordinates::new(35.5, 139.0)) < 1.0);

    app.entry.grid.clear();
    app.open_map_card_from_keyboard();
    assert!(
        app.world_map
            .card
            .take()
            .expect("card")
            .locator
            .starts_with("JO81")
    );
}

/// F-03: w kolejnych klatkach bez zmian mapa niczego nie liczy od nowa, a po zmianie liczy raz
/// tylko to, co się zmieniło.
#[test]
fn v160_3b_unchanged_frames_rebuild_nothing_on_the_map() {
    for kind in [MapKind::World, MapKind::Azimuthal] {
        let clock = ManualClock::at(1_766_649_600);
        let mut app = station("JO81", 40.0);
        app.feeds.clock = clock.clone();
        app.config.world_map.view = kind;
        app.entry.grid = "PM95".to_string();
        let spot = |call: &str| s9_spot(call, 14_010.0, "CW");
        app.cluster.spots.replace_all(vec![spot("JA1XX")]);
        let ctx = egui::Context::default();
        let builds = |app: &SpLogApp| {
            let map = &app.world_map;
            [
                map.surface.builds,
                map.base_layer.builds,
                map.night.builds,
                map.night_shapes.builds,
                map.spot_places.builds,
                map.marker_places.builds,
                map.beam.builds,
                map.route.builds,
            ]
        };
        s17g_warm_up(&ctx, &mut app, &mut map_view);
        let first = builds(&app);
        for _ in 0..5 {
            clock.advance(1);
            s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        }
        assert_eq!(builds(&app), first, "{kind:?}: unchanged frames");
        let changed = |app: &SpLogApp, before: [u64; 8]| {
            let mut now = builds(app);
            for (now, before) in now.iter_mut().zip(before) {
                *now -= before;
            }
            now
        };
        clock.advance(60);
        s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        assert_eq!(changed(&app, first), [0, 0, 1, 1, 0, 0, 0, 0], "a minute");
        app.cluster
            .spots
            .replace_all(vec![spot("JA1XX"), spot("K1XX")]);
        s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        assert_eq!(changed(&app, first), [0, 0, 1, 1, 1, 0, 0, 0], "a spot");
        app.cat.rotor_state.azimuth_deg = 41.0;
        app.cat.rotor_state.connected = true;
        s17g_frame(&ctx, &mut app, Vec::new(), &mut map_view);
        assert_eq!(changed(&app, first), [0, 0, 1, 1, 1, 0, 1, 0], "the rotor");
    }
}

/// Cień nocy liczy się w klatce raz na minutę, więc jego siatka ma stałą, małą wielkość, także
/// gdy antypody stacji leżą w nocy. W każdym miejscu ma siłę zgodną z wysokością Słońca.
#[test]
fn v160_3b_the_night_on_the_azimuthal_map_is_light_and_true() {
    let expected = |at, sun| {
        let zenith = calculate_distance_km(at, sun) / HALF_CIRCUMFERENCE_KM * 180.0;
        let steps = [(84.0, 0.0), (90.0, 0.45), (96.0, 0.8), (108.0, 1.0)];
        let step = steps.windows(2).find(|pair| zenith <= pair[1].0);
        step.map_or(1.0, |pair| {
            let part = (zenith - pair[0].0) / (pair[1].0 - pair[0].0);
            pair[0].1 + (pair[1].1 - pair[0].1) * part.max(0.0)
        })
    };
    let place = Coordinates::new;
    for (station, sun) in [
        (place(51.5, 17.0), place(-23.4, 0.0)),
        (place(-41.5, 175.0), place(-23.4, 170.0)),
        (place(-41.5, 175.0), place(23.4, -100.0)),
        (place(0.1, 30.0), place(0.0, 75.0)),
    ] {
        let projection = MapProjection::Azimuthal(Azimuthal::new(station));
        let shade = NightPlane::new(&projection, sun).shade;
        let triangles = shade.indices.as_chunks::<3>().0;
        assert!(triangles.len() <= 22_000, "{station:?} {}", triangles.len());
        for (lat, lon) in (-8..=8).flat_map(|i| (-7..=7).map(move |j| (i, j))) {
            let at = place(f64::from(lat) * 10.7, f64::from(lon) * 23.9);
            let [x, y] = projection.plane(at);
            let drawn = triangles.iter().find_map(|triangle| {
                let [a, b, c] = triangle.map(|i| shade.positions[i as usize]);
                let side = |a: [f64; 2], b: [f64; 2], [x, y]: [f64; 2]| {
                    (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
                };
                let area = side(a, b, c);
                let parts = [side(b, c, [x, y]), side(c, a, [x, y]), side(a, b, [x, y])];
                let parts = parts.map(|part| part / area);
                let values = triangle.map(|i| f64::from(shade.values[i as usize]));
                (parts.iter().all(|part| *part >= -1e-9))
                    .then(|| parts.iter().zip(values).map(|(p, v)| p * v).sum::<f64>())
            });
            let (drawn, expected) = (drawn.unwrap_or(0.0), expected(at, sun));
            assert!((drawn - expected).abs() < 0.06, "{at:?} {drawn} {expected}");
        }
    }
}
