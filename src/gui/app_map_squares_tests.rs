// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kwadraty lokatora na obu mapach (`v1.6.0` #4, `4A` commit 5).

use super::callers::{Station, en, hear, station};
use super::map::{map_view, texts};
use super::*;
use crate::core::awards::views::SlotStatus;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::station::{MapKind, SquareLayer, WorldMapSettings};
use crate::core::worked_squares::Square;
use crate::digital::callers_view::HiddenBy;
use crate::gui::map_squares::{Cell, MAX_CELLS};
use crate::gui::state::Tile;
use crate::gui::state::callers::WsjtxView;

fn cell(app: &SpLogApp, name: &str) -> Option<Cell> {
    app.world_map.squares.value().cells.get(name).cloned()
}

fn frame(ctx: &egui::Context, app: &mut SpLogApp) -> Vec<egui::epaint::ClippedShape> {
    s17g_frame(ctx, app, Vec::new(), &mut map_view)
}

/// Środek kwadratu na płótnie z ostatniej klatki.
fn place(app: &SpLogApp, name: &str) -> egui::Pos2 {
    let (lat, lon) = Square::of(name).unwrap().corner();
    let view = app.world_map.last_view.unwrap();
    view.pos(crate::core::geo::Coordinates::new(lat + 0.5, lon + 1.0))
}

/// JO90 i KO02 słychać na 20 m, a PM95 jest w dzienniku.
fn heard() -> Station {
    let mut station = station();
    let app = &mut station.app;
    let mut qso = QsoRecord::new("JA1XX", "20m", "FT8");
    qso.qso_date = "20260102".to_string();
    qso.time_on = "115900".to_string();
    qso.gridsquare = Some("PM95".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    let write = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    write.unwrap();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let messages = [
        "CQ SP9ABC JO90",
        "CQ SP9XYZ JO90",
        "CQ SP5AA KO02",
        "CQ JA2XX PM95",
        "K1ABC SP1XX RR73",
        "CQ DL1AA",
    ];
    hear(app, "WSJT-X", 14_074_000, &messages);
    app.config.world_map.squares = SquareLayer::Heard;
    app.config.world_map.squares_band = "20m".to_string();
    station
}

/// Kwadraty tylko z odebranych lokatorów; kraj ze znaku i `RR73` nie tworzą żadnego.
#[tokio::test]
async fn v160_4a_squares_show_only_received_locators() {
    let Station { mut app, .. } = heard();
    for view in [MapKind::World, MapKind::Azimuthal] {
        app.config.world_map.view = view;
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut map_view);
        let cells = app.world_map.squares.value();
        let fields = cells.fields;
        let names: Vec<&str> = cells.cells.keys().map(String::as_str).collect();
        let expected: &[&str] = if fields {
            &["JO", "KO", "PM"]
        } else {
            &["JO90", "KO02", "PM95"]
        };
        assert_eq!(names, expected, "{view:?}");
        let jo = cell(&app, expected[0]).unwrap();
        assert_eq!(jo.calls.len(), 2);
        assert_eq!(jo.best_snr, Some(-8));
        assert_eq!((jo.log, jo.wanted), (Some(SlotStatus::Needed), 1));
        let pm = cell(&app, expected[2]).unwrap();
        assert_eq!((pm.log, pm.wanted), (Some(SlotStatus::Worked), 0));
    }
}

/// Okno czasu, pasmo i widok dziennika; klatki bez zmian niczego nie liczą.
#[tokio::test]
async fn v160_4a_the_square_layer_is_built_only_after_a_change() {
    let Station { mut app, clock, .. } = heard();
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut map_view);
    let builds = |app: &SpLogApp| {
        (
            app.world_map.squares.builds,
            app.world_map.square_shapes.builds,
        )
    };
    let before = builds(&app);
    for _ in 0..20 {
        app.poll_wsjtx();
        frame(&ctx, &mut app);
    }
    assert_eq!(builds(&app), before);

    let count = |app: &SpLogApp| app.world_map.squares.value().cells.len();
    clock.advance(20 * 60);
    for (minutes, squares) in [(15, 0), (60, 3), (0, 3)] {
        app.config.world_map.squares_minutes = minutes;
        frame(&ctx, &mut app);
        assert_eq!(count(&app), squares, "{minutes}");
    }
    app.config.world_map.squares_band = "40m".to_string();
    frame(&ctx, &mut app);
    assert_eq!(count(&app), 0);

    app.config.world_map.squares_band.clear();
    app.entry.band = "20m".to_string();
    app.config.world_map.squares = SquareLayer::Worked;
    frame(&ctx, &mut app);
    let worked: Vec<_> = app.world_map.squares.value().cells.values().collect();
    assert_eq!(worked.len(), 3);
    let done = worked.iter().filter(|cell| cell.calls.is_empty());
    assert_eq!(done.count(), 1, "the worked square stays worked");
    let wanted: usize = worked.iter().map(|cell| cell.wanted).sum();
    assert_eq!(wanted, 2, "heard and not worked");

    app.active_journal.id = "PORTABLE".to_string();
    app.config.world_map.squares = SquareLayer::Heard;
    frame(&ctx, &mut app);
    let cells = app.world_map.squares.value().cells.values();
    assert!(cells.clone().count() > 0);
    for cell in cells {
        assert_eq!((cell.log, cell.wanted), (None, 0), "the log is loading");
    }
}

/// Daleki widok i nadmiar kwadratów dają pola dwuznakowe, a przybliżenie kwadraty.
#[tokio::test]
async fn v160_4a_far_and_crowded_views_merge_squares_into_fields() {
    let Station { mut app, .. } = heard();
    app.config.world_map.squares_minutes = 0;
    let band = "20m";
    for n in 0..MAX_CELLS + 500 {
        let letter = |n: usize| char::from(b'A' + (n % 18) as u8);
        let name = format!("{}{}{:02}", letter(n / 100 / 18), letter(n / 100), n % 100);
        let squares = &mut app.digital.wsjtx.squares;
        squares.add(&name, band, &format!("K{n}A"), 0, 1_798_113_600);
    }
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut map_view);
    let cells = app.world_map.squares.value();
    assert!(cells.fields);
    assert!(cells.cells.len() <= 18 * 18);
    assert!(cells.cells.keys().all(|name| name.len() == 2));
}

/// Wskazanie kwadratu mówi, co w nim słychać; kliknięcie otwiera listę tylko tych stacji.
#[tokio::test]
async fn v160_4a_a_click_on_a_square_filters_the_station_list() {
    let Station {
        mut app, mut rx, ..
    } = heard();
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    s17g_warm_up(&ctx, &mut app, &mut map_view);
    let at = place(&app, "JO90");
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(at)],
        &mut map_view,
    );
    let mut shown = Vec::new();
    for _ in 0..30 {
        shown = texts(&frame(&ctx, &mut app));
    }
    let new = en(key::MAP_SQUARES_LOG_NEW);
    assert!(shown.iter().any(|text| text.contains(new)), "{shown:?}");
    assert!(
        shown.iter().any(|text| text.contains("SP9ABC")),
        "{shown:?}"
    );

    for pressed in [true, false] {
        s17g_frame(
            &ctx,
            &mut app,
            vec![s17g_pointer(at, pressed)],
            &mut map_view,
        );
    }
    let callers = &app.digital.wsjtx.callers;
    let (square, band) = callers.square.clone().unwrap();
    assert!("JO90".starts_with(&square) && band == "20m");
    assert_eq!(callers.view, WsjtxView::Stations);
    assert!(app.world_map.card.is_none());
    let now = app.feeds.clock.now().unix;
    app.refresh_caller_view(now, false);
    let callers = &app.digital.wsjtx.callers;
    let mut calls: Vec<&str> = callers.shown.iter().map(|row| row.call.as_str()).collect();
    calls.sort_unstable();
    assert_eq!(calls, ["SP9ABC", "SP9XYZ"]);
    assert!(callers.hidden[&HiddenBy::Square] >= 3);
    assert_eq!(s8_sent(&mut rx), [], "the map never transmits");
}

/// Nieznana warstwa i brak pól w starej konfiguracji to warstwa wyłączona.
#[test]
fn v160_4a_the_square_layer_is_off_in_an_old_configuration() {
    for text in [r#"{"view":"world"}"#, r#"{"squares":"rivers"}"#] {
        let settings: WorldMapSettings = serde_json::from_str(text).unwrap();
        assert_eq!(settings.squares, SquareLayer::Off);
        assert_eq!(settings.squares_minutes, 60);
    }
}

/// Ustawienia warstwy i opis mapy mają nazwy w każdym języku.
#[tokio::test]
async fn v160_4a_the_square_layer_is_named_for_a_screen_reader() {
    let Station { mut app, .. } = heard();
    app.open_tile(Tile::WorldMap);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, map_view);
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        let combos = tree.names_with_role(egui::accesskit::Role::ComboBox);
        let name = tr(key::MAP_SQUARES_TIME, lang);
        assert!(
            combos.iter().any(|combo| combo.contains(name)),
            "{combos:?}"
        );
    }
}

/// Teksty z prostokątami po ustaleniu układu w oknie o podanej szerokości.
fn laid_out(
    app: &mut SpLogApp,
    width: f32,
    draw: fn(&mut SpLogApp, &mut egui::Ui),
) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..3 {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| draw(app, ui));
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    texts
}

/// Listy wyboru nie zawijają się same: bez pomocy wychodziły poza ekran i nie dało się ich użyć.
#[tokio::test]
async fn v160_4a_the_layer_and_filter_choices_fit_a_narrow_view() {
    let Station { mut app, .. } = heard();
    app.config.world_map.squares = SquareLayer::Worked;
    app.config.callers.filter.min_snr = Some(-15);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let time = Msg::new(key::MAP_SQUARES_MINUTES)
            .arg("n", app.config.world_map.squares_minutes)
            .text(lang);
        let layer = tr(key::MAP_SQUARES_LAYER_WORKED, lang);
        for width in [420.0, 700.0, 1_100.0, 1_600.0] {
            let texts = laid_out(&mut app, width, map_view);
            for wanted in [layer, time.as_str(), "20m"] {
                let place = texts.iter().find(|(text, _)| text == wanted);
                let (_, rect) = place.unwrap_or_else(|| panic!("{wanted} {lang:?} {width}"));
                assert!(rect.right() <= width, "{wanted} {lang:?} {width}: {rect:?}");
            }
        }
        for width in [420.0, 700.0] {
            let filters: fn(&mut SpLogApp, &mut egui::Ui) = |app, ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    crate::gui::callers_panel::render(app, ui);
                });
            };
            let texts = laid_out(&mut app, width, filters);
            let all = tr(key::HEARING_ALL, lang);
            let choices = texts.iter().filter(|(text, _)| text == all);
            let right: Vec<f32> = choices.map(|(_, rect)| rect.right()).collect();
            assert!(right.len() >= 3, "{lang:?} {width}");
            assert!(
                right.iter().all(|x| *x <= width),
                "{lang:?} {width}: {right:?}"
            );
        }
    }
}

/// Strzałki i znak kwadratu są we wbudowanych czcionkach, więc widać je bez czcionek systemu.
#[test]
fn v160_4a_list_and_map_symbols_have_a_glyph() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let drawn = |text: &str| {
            let font = egui::FontId::proportional(12.0);
            let galley = ui.fonts_mut(|f| {
                f.layout_no_wrap(text.to_string(), font, egui::Color32::PLACEHOLDER)
            });
            galley.rows[0].glyphs[0].uv_rect
        };
        let missing = drawn("\u{E123}");
        for symbol in [
            crate::gui::callers_panel::EARLIER,
            crate::gui::callers_panel::LATER,
            crate::gui::map_squares::WANTED,
        ] {
            assert_ne!(drawn(symbol), missing, "{symbol}");
        }
    });
    output.textures_delta.clear();
}
