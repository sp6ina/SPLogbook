// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::geo::{
    Coordinates, calculate_solar_position, distance_text, locator_to_coordinates,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::map_point::subsolar_point;
use crate::core::map_projection::{Azimuthal, MapProjection, Route};
use crate::core::station::{MapKind, WorldMapSettings};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::bandmap_spots::spot_tooltip;
use crate::gui::call_advice_view::AdviceMark;
use crate::gui::hearing_view;
use crate::gui::map_data;
use crate::gui::map_layers::{
    self, BeamPlane, MapSurface, NightPlane, Pointer, RoutePlane, SectorPlane,
};
use crate::gui::map_squares;
use crate::gui::map_view::MapView;
use crate::gui::spot_status::legend;
use crate::gui::state::world_map::{MapBaseKey, QsoMarker};
use crate::gui::theme::{ColorExt, Palette, ThemeExt, undock_button};
use eframe::egui;

// Kontury lądów: Natural Earth 110m Land (Public Domain), patrz `map_data`.

/// Ikony rysowane wektorowo (bez glifów emoji, które bywają `☐` na części systemów).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapIcon {
    Sun,
    Moon,
    Compass,
    Beam,
}

/// Rysuje ikonę o boku `size` wycentrowaną w `center`.
pub fn paint_map_icon(
    painter: &egui::Painter,
    icon: MapIcon,
    center: egui::Pos2,
    size: f32,
    color: egui::Color32,
) {
    let r = size * 0.5;
    let stroke = egui::Stroke::new((size / 12.0).max(1.0), color);
    match icon {
        MapIcon::Sun => {
            painter.circle_filled(center, r * 0.45, color);
            for i in 0..8_u8 {
                let angle = f32::from(i) * std::f32::consts::FRAC_PI_4;
                let dir = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment([center + dir * (r * 0.65), center + dir * r], stroke);
            }
        }
        MapIcon::Moon => {
            let points = crescent_points(center, r);
            let flat: Vec<[f32; 2]> = points.iter().map(|p| [p.x, p.y]).collect();
            let mut mesh = egui::Mesh::default();
            for point in &points {
                mesh.colored_vertex(*point, color);
            }
            for [a, b, c] in map_data::triangulate(&flat) {
                mesh.add_triangle(a as u32, b as u32, c as u32);
            }
            painter.add(egui::Shape::mesh(mesh));
        }
        MapIcon::Compass => {
            painter.circle_stroke(center, r * 0.9, stroke);
            let tip = center + egui::vec2(0.0, -r * 0.75);
            let tail = center + egui::vec2(0.0, r * 0.75);
            let side = egui::vec2(r * 0.25, 0.0);
            painter.add(egui::Shape::convex_polygon(
                vec![tip, center + side, tail, center - side],
                color,
                egui::Stroke::NONE,
            ));
        }
        MapIcon::Beam => {
            let apex = center + egui::vec2(0.0, r * 0.8);
            let mut arc = Vec::new();
            for i in 0..=8_u8 {
                let angle = (-40.0_f32 + 10.0 * f32::from(i)).to_radians();
                arc.push(apex + egui::vec2(angle.sin(), -angle.cos()) * (r * 1.6));
            }
            painter.line_segment([apex, arc[0]], stroke);
            painter.line_segment([apex, arc[arc.len() - 1]], stroke);
            painter.add(egui::Shape::line(arc, stroke));
        }
    }
}

/// Punkty półksiężyca (wielokąt wklęsły: łuk zewnętrzny + łuk wewnętrzny) o promieniu `r`.
fn crescent_points(center: egui::Pos2, r: f32) -> Vec<egui::Pos2> {
    // Okrąg zewnętrzny (0,0; 1) minus okrąg wewnętrzny (0,5; 0,8): przecięcia w ±52,4° / ±82,1°.
    let mut points = Vec::new();
    for i in 0..=20_u8 {
        let angle = (52.4_f32 + (307.6 - 52.4) * f32::from(i) / 20.0).to_radians();
        points.push(center + egui::vec2(angle.cos(), angle.sin()) * r);
    }
    for i in 0..=20_u8 {
        let angle = (277.9_f32 - (277.9 - 82.1) * f32::from(i) / 20.0).to_radians();
        points.push(center + egui::vec2(0.5 + 0.8 * angle.cos(), 0.8 * angle.sin()) * r);
    }
    points
}

/// Etykieta z ikoną wektorową.
///
/// Bez zagnieżdżonego `ui.horizontal`: w pasku z zawijaniem zagnieżdżony układ nie zawija
/// się i rozpychałby panel poza szerokość kafelka.
fn icon_label(ui: &mut egui::Ui, icon: MapIcon, color: egui::Color32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    paint_map_icon(ui.painter(), icon, rect.center(), 14.0, color);
    ui.label(egui::RichText::new(text).color(color));
}

/// Checkbox z ikoną wektorową przed etykietą.
fn icon_checkbox(
    ui: &mut egui::Ui,
    icon: MapIcon,
    color: egui::Color32,
    value: &mut bool,
    text: &str,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    paint_map_icon(ui.painter(), icon, rect.center(), 14.0, color);
    ui.checkbox(value, text);
}

/// Appends a filled octagon (a dot at marker size) to `mesh` as a triangle fan.
fn push_dot(mesh: &mut egui::epaint::Mesh, center: egui::Pos2, radius: f32, color: egui::Color32) {
    const SIDES: u32 = 8;
    let Ok(base) = u32::try_from(mesh.vertices.len()) else {
        return;
    };
    mesh.colored_vertex(center, color);
    for i in 0..SIDES {
        let angle = std::f32::consts::TAU * i as f32 / SIDES as f32;
        mesh.colored_vertex(
            center + radius * egui::vec2(angle.cos(), angle.sin()),
            color,
        );
    }
    for i in 0..SIDES {
        mesh.add_triangle(base, base + 1 + i, base + 1 + (i + 1) % SIDES);
    }
}

/// Kierunek anteny z rotora, gdy jest znany: rotor podłączony, w ruchu albo z wykonanym
/// poleceniem. Bez rotora program nie zna kierunku anteny.
#[must_use]
pub fn antenna_azimuth(rotor: &crate::cat::rotor::RotorState) -> Option<f32> {
    let known = rotor.connected || rotor.moving || rotor.azimuth_deg != 0.0;
    known.then_some(rotor.azimuth_deg)
}

/// Azymut wiązki: z rotora, a bez niego kierunek na korespondenta; bez żadnego źródła `None`
/// (żadnego mylącego „0°” na stacji domowej).
#[must_use]
pub fn beam_azimuth(
    rotor: &crate::cat::rotor::RotorState,
    dx_bearing_deg: Option<f32>,
) -> Option<f32> {
    antenna_azimuth(rotor).or_else(|| dx_bearing_deg.filter(|b| b.is_finite() && *b >= 0.0))
}

/// Etykieta stacji domowej: znak (z lokatorem, jeśli jest), a przy pustym znaku — sam lokator
/// lub nic.
#[must_use]
pub fn home_label(callsign: &str, gridsquare: &str) -> Option<String> {
    match (callsign.trim(), gridsquare.trim()) {
        ("", "") => None,
        ("", grid) => Some(grid.to_string()),
        (call, "") => Some(call.to_string()),
        (call, grid) => Some(format!("{call} ({grid})")),
    }
}

/// Stan widoku mapy. `pan` jest znormalizowany względem rozmiaru prostokąta rzutu
/// (1.0 = szerokość/wysokość mapy), więc zmiana rozmiaru kafelka nie wyrzuca mapy z kadru.
#[derive(Clone, Copy, Debug)]
struct MapState {
    zoom: f32,
    pan: egui::Vec2,
}
impl Default for MapState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
        }
    }
}

const MIN_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 5.0;
/// Najmniejszy bok płótna, przy którym rysowany jest kompas (poniżej zasłaniałby mapę).
const COMPASS_MIN_CANVAS: f32 = 150.0;
/// Najmniejszy bok płótna, przy którym pokazywane są przyciski przybliżania.
const ZOOM_BUTTONS_MIN_CANVAS: f32 = 110.0;

/// Miejsce na podpisy azymutów dookoła mapy azymutalnej.
const RIM_MARGIN: f32 = 20.0;

/// Największy prostokąt mapy mieszczący się w `canvas`, wyśrodkowany: `2:1` dla mapy
/// prostokątnej, a dla azymutalnej kwadrat z miejscem na podpisy azymutów.
fn fit_map_rect(canvas: egui::Rect, projection: &MapProjection) -> egui::Rect {
    let aspect = projection.aspect();
    let margin = match projection {
        MapProjection::World => 0.0,
        MapProjection::Azimuthal(_) => {
            RIM_MARGIN.min(canvas.width().min(canvas.height()).max(0.0) * 0.08)
        }
    };
    let width = (canvas.width() - 2.0 * margin).max(0.0);
    let height = (canvas.height() - 2.0 * margin).max(0.0);
    let (map_w, map_h) = if width >= height * aspect {
        (height * aspect, height)
    } else {
        (width, width / aspect)
    };
    egui::Rect::from_center_size(canvas.center(), egui::vec2(map_w, map_h))
}

/// Ogranicza znormalizowane przesunięcie tak, aby przybliżona mapa zawsze pokrywała
/// płótno (brak pustych pasów); przy `zoom <= 1` mapa wraca idealnie na środek.
fn clamp_pan(pan: egui::Vec2, zoom: f32, canvas: egui::Rect, map: egui::Rect) -> egui::Vec2 {
    if zoom.is_nan() || zoom <= MIN_ZOOM || !pan.x.is_finite() || !pan.y.is_finite() {
        return egui::Vec2::ZERO;
    }
    let axis = |value: f32, map_size: f32, canvas_size: f32| -> f32 {
        if map_size <= 0.0 {
            return 0.0;
        }
        let limit = ((map_size * zoom - canvas_size) / 2.0).max(0.0);
        (value * map_size).clamp(-limit, limit) / map_size
    };
    egui::vec2(
        axis(pan.x, map.width(), canvas.width()),
        axis(pan.y, map.height(), canvas.height()),
    )
}

/// Promień tarczy kompasu proporcjonalny do mniejszego boku płótna; `None`, gdy płótno
/// jest tak małe, że kompas zasłaniałby mapę.
fn compass_radius(canvas: egui::Rect) -> Option<f32> {
    let side = canvas.width().min(canvas.height());
    (side >= COMPASS_MIN_CANVAS).then(|| (side * 0.14).clamp(26.0, 48.0))
}

/// Środek tarczy kompasu w prawym górnym rogu płótna (zawsze w całości wewnątrz).
fn compass_center(canvas: egui::Rect, radius: f32) -> egui::Pos2 {
    canvas.right_top() + egui::vec2(-(radius + 8.0), radius + 8.0)
}

pub fn render_world_map_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_world_map.visible {
        return;
    }

    let lang = app.gui.appearance.language;

    // Obsługa Multi-Viewport (niezależne okno OS)
    if app.views.panel_world_map.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("world_map_viewport"),
            format!("🗺 {} - SPLogbook", tr(key::MAP_WORLD_TITLE, lang)),
            [900.0, 560.0],
            [460.0, 300.0],
            app.views.panel_world_map.saved_pos,
            app.views.panel_world_map.saved_size,
            |app, ui| {
                egui::Panel::top("world_map_vp_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let palette = ui.palette();
                        if crate::gui::theme::dock_button(
                            ui,
                            &palette,
                            tr(key::WINDOW_DOCK, lang),
                            tr(key::WINDOW_DOCK_TOOLTIP, lang),
                        )
                        .clicked()
                        {
                            dock_back = true;
                        }
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_world_map_content(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_world_map.saved_pos != Some(pos)
                || app.views.panel_world_map.saved_size != Some(size))
        {
            app.views.panel_world_map.saved_pos = Some(pos);
            app.views.panel_world_map.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("world_map");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_world_map.visible = false;
            app.views.panel_world_map.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut is_open = app.views.panel_world_map.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);

    let default_pos = [screen.min.x + 488.0, screen.min.y + 8.0];
    let default_size = [mid_w, (screen.height() - 20.0).max(450.0)];

    let mut win = egui::Window::new(
        egui::RichText::new(format!("   🗺 {}", tr(key::MAP_WORLD_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut is_open)
    .min_size([400.0, 300.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_world_map.saved_pos {
        let raw_sz = app.views.panel_world_map.saved_size.unwrap_or(default_size);
        let max_w = (screen.width() - 24.0).max(420.0);
        let max_h = (screen.height() - 24.0).max(320.0);
        let sz = [raw_sz[0].clamp(400.0, max_w), raw_sz[1].clamp(300.0, max_h)];
        win = win
            .current_pos(pos)
            .default_size(sz)
            .max_size([max_w, max_h]);
    } else {
        let max_w = (screen.width() - 24.0).max(420.0);
        let max_h = (screen.height() - 24.0).max(320.0);
        win = win
            .default_pos(default_pos)
            .default_size(default_size)
            .max_size([max_w, max_h]);
    }

    let win_res = win.show(ctx, |ui| {
        render_world_map_content(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "world_map_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_world_map.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_world_map.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            app.views.panel_world_map.saved_pos = Some(new_pos);
            app.views.panel_world_map.saved_size = Some(new_size);
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !is_open {
        app.views.panel_world_map.visible = false;
        app.world_map.show_window = false;
        app.save_station_config();
    }
}

/// To, co warstwy jednej klatki mapy mają wspólne.
struct Scene {
    view: MapView,
    canvas: egui::Rect,
    palette: Palette,
    lang: Language,
    station: Option<Coordinates>,
    dx: Option<Coordinates>,
    route: Option<Route>,
    /// Kierunek anteny według rotora.
    antenna: Option<f32>,
    /// Kursor nad mapą, gdy nie zasłania jej kompas, przycisk ani karta.
    pointer: Option<egui::Pos2>,
}

impl Scene {
    fn pointers(&self) -> Vec<(Pointer, f32)> {
        let dx = self.route.map(|route| route.short_deg as f32);
        let antenna = self.antenna.map(|bearing| (Pointer::Antenna, bearing));
        let marks = [antenna, dx.map(|bearing| (Pointer::Correspondent, bearing))];
        marks.into_iter().flatten().collect()
    }
}

/// Dzień roku i godzina UTC dla czasu uniksowego.
fn utc_day_and_hours(unix: i64) -> (u32, f64) {
    let at = jiff::Timestamp::from_second(unix).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let at = jiff::tz::TimeZone::UTC.to_datetime(at);
    let hours = f64::from(at.hour()) + f64::from(at.minute()) / 60.0;
    (u32::try_from(at.day_of_year()).unwrap_or(1), hours)
}

impl Scene {
    /// Scena bez płótna; dopisuje je [`canvas`].
    fn new(app: &SpLogApp, palette: &Palette) -> Self {
        // Bez lokatora nie ma stacji: ani trasy, ani dnia i nocy „u mnie”.
        let station = locator_to_coordinates(&app.config.station.gridsquare).ok();
        let dx = app.map_correspondent();
        let route = (station.zip(dx)).map(|(from, to)| Route::between(from, to));
        Self {
            view: MapView {
                projection: match (app.config.world_map.view, station) {
                    (MapKind::Azimuthal, Some(at)) => MapProjection::Azimuthal(Azimuthal::new(at)),
                    _ => MapProjection::World,
                },
                rect: egui::Rect::ZERO,
                zoom: MIN_ZOOM,
                pan: egui::Vec2::ZERO,
            },
            canvas: egui::Rect::ZERO,
            palette: *palette,
            lang: app.gui.appearance.language,
            station,
            dx,
            route,
            antenna: antenna_azimuth(&app.cat.rotor_state),
            pointer: None,
        }
    }
}

pub fn render_world_map_content(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let palette = ui.palette();
    ui.vertical(|ui| {
        let mut scene = Scene::new(app, &palette);
        let minute = app.feeds.clock.now().unix.div_euclid(60);
        let time = utc_day_and_hours(minute * 60);
        toolbar(app, ui, &scene, time);
        // Pasek mógł zmienić widok mapy.
        scene.view = Scene::new(app, &palette).view;
        ui.add_space(2.0);
        let response = canvas(app, ui, &mut scene);
        let painter = ui.painter_at(scene.canvas);
        draw_base(app, ui, &painter, &scene);
        draw_night(app, &painter, &scene, (minute, time));

        // Kompas zasłania mapę pod sobą: klik w niego obraca antenę i nie trafia w spot.
        let compass = (app.world_map.show_compass)
            .then(|| compass_radius(scene.canvas))
            .flatten()
            .map(|radius| (compass_center(scene.canvas, radius), radius));
        let pointer = (response.interact_pointer_pos()).or_else(|| response.hover_pos());
        let on_compass = compass
            .zip(pointer)
            .filter(|((center, radius), pos)| (*pos - *center).length() <= *radius)
            .map(|((center, _), pos)| pos - center);
        scene.pointer = pointer.filter(|_| on_compass.is_none());
        // `clicked()` to także `Enter` na płótnie z fokusem, bez miejsca na mapie.
        let clicked = response.clicked_by(egui::PointerButton::Primary);
        if response.clicked() && !clicked {
            app.open_map_card_from_keyboard();
        }

        let (view, clip) = (&scene.view, scene.canvas);
        let square = map_squares::draw(app, &painter, view, clip, &palette, scene.pointer);
        if app.config.world_map.heard {
            draw_heard(app, &painter, &scene, &response);
        }
        let spot = draw_spots(app, &painter, &scene, &response);
        if let Some(square) = square.as_ref().filter(|_| spot.is_none()) {
            map_squares::tip(app, &response, square);
        }
        draw_markers(app, &painter, &scene);
        let advice = crate::gui::call_advice_view::marks(app, ui.ctx());
        draw_advice(&advice, &painter, &scene);
        draw_stations(app, &painter, &scene);
        if let Some(compass) = compass {
            draw_compass(&painter, &scene, compass);
        }
        let pointers = scene.pointers();
        map_layers::draw_pointers(
            &painter,
            &scene.view,
            scene.canvas,
            &palette,
            &pointers,
            scene.lang,
        );
        a11y::canvas_summary(&response, || summary(app, &advice, &scene));

        if clicked {
            if let Some(from_center) = on_compass {
                let bearing = from_center.x.atan2(-from_center.y).to_degrees();
                app.rotate_antenna_to(bearing.rem_euclid(360.0));
            } else if let Some(index) = spot {
                let spot = app.cluster.spots[index].clone();
                app.cluster.advice.selected = Some(spot.dx_call.clone());
                app.tune_to_cluster_spot(&spot);
            } else if square.is_some_and(|square| map_squares::show_stations(app, &square)) {
                // Lista stacji pokazuje teraz ten kwadrat.
            } else if let Some(at) = scene.pointer.and_then(|pos| scene.view.point_at(pos)) {
                app.open_map_card(at, false);
            }
        }
        crate::gui::map_card::render(app, ui, scene.canvas, scene.station, time);
    });
}

/// Mapa odbiorców w oknie „Kto mnie słyszy”: te same warstwy i widok co na mapie świata, bez
/// spotów, znaczników QSO i korespondenta. Ma własne przybliżenie i własną pamięć warstw.
pub(crate) fn render_hearing_map(app: &mut SpLogApp, ui: &mut egui::Ui, height: f32) {
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_ui(size, |ui| {
        ui.set_max_size(size);
        std::mem::swap(&mut app.world_map, &mut app.hearing.map);
        let mut scene = Scene::new(app, &ui.palette());
        (scene.dx, scene.route) = (None, None);
        let response = canvas(app, ui, &mut scene);
        let painter = ui.painter_at(scene.canvas);
        let minute = app.feeds.clock.now().unix.div_euclid(60);
        draw_base(app, ui, &painter, &scene);
        let time = utc_day_and_hours(minute * 60);
        draw_night(app, &painter, &scene, (minute, time));
        scene.pointer = response.hover_pos();
        draw_heard(app, &painter, &scene, &response);
        if let Some(station) = scene.station {
            let (accent, ring) = (scene.palette.accent, scene.palette.text_primary);
            let label = home_label(&app.config.station.callsign, "");
            draw_station(&painter, scene.view.pos(station), accent, ring, label);
        }
        std::mem::swap(&mut app.world_map, &mut app.hearing.map);
        a11y::canvas_summary(&response, || {
            Msg::new(key::A11Y_HEARING_MAP)
                .arg("marks", app.hearing.marks.len())
                .arg("lost", app.hearing.lost)
                .text(scene.lang)
        });
    });
}

/// Cień nocy, linia zmierzchu, Słońce i Księżyc; liczone raz na minutę.
fn draw_night(
    app: &mut SpLogApp,
    painter: &egui::Painter,
    scene: &Scene,
    (minute, time): (i64, (u32, f64)),
) {
    let (map, projection) = (scene.palette.map, scene.view.projection);
    let state = &mut app.world_map;
    state.night.refresh((minute, projection), || {
        NightPlane::new(&projection, subsolar_point(time.0, time.1))
    });
    let night = state.night.value();
    (state.night_shapes).refresh((minute, scene.view, map), || night.shapes(&scene.view, map));
    painter.extend(state.night_shapes.value().iter().cloned());
    let sun = scene.view.place(night.sun);
    painter.circle_stroke(sun, 11.0, egui::Stroke::new(1.5_f32, map.sun_halo));
    paint_map_icon(painter, MapIcon::Sun, sun, 18.0, map.sun);
    let moon = scene.view.place(night.moon);
    paint_map_icon(painter, MapIcon::Moon, moon, 14.0, map.moon);
}

/// Najwięcej odbiorców w jednej podpowiedzi.
const HEARD_TIP_LINES: usize = 8;

/// „Kto mnie słyszy”: znaki odbiorców i zaznaczony kierunek. Miejsca i kształty są liczone
/// tylko po zmianie zgłoszeń, filtrów albo widoku.
fn draw_heard(
    app: &mut SpLogApp,
    painter: &egui::Painter,
    scene: &Scene,
    response: &egui::Response,
) {
    app.refresh_hearing_rows();
    let (map, projection) = (scene.palette.map, scene.view.projection);
    let (state, hearing) = (&mut app.world_map, &app.hearing);
    let frame = (painter.ctx()).cumulative_frame_nr_for(egui::ViewportId::ROOT);
    let hovered = (hearing.hovered_sector).filter(|(_, at)| frame.saturating_sub(*at) <= 1);
    let sector = hovered.map(|(sector, _)| sector).or(hearing.sector);
    if let Some((station, sector)) = scene.station.zip(sector) {
        let key = (station, sector, projection);
        (state.sector).refresh(key, || SectorPlane::new(&projection, station, sector));
        let bounds = scene.canvas.intersect(scene.view.bounds());
        let painter = painter.with_clip_rect(bounds);
        (state.sector.value()).draw(&painter, &scene.view, &scene.palette);
    }
    let marks = &hearing.marks;
    (state.heard_places).refresh((hearing.version, projection), || {
        marks.iter().map(|mark| projection.plane(mark.at)).collect()
    });
    let places = state.heard_places.value();
    (state.heard_shapes).refresh((hearing.version, scene.view, map), || {
        let mut shapes = Vec::with_capacity(marks.len());
        for (mark, place) in marks.iter().zip(places) {
            let pos = scene.view.place(*place);
            let color = scene.palette.band_color(mark.band);
            let edge = map.ocean;
            shapes.push(map_layers::heard_shape(
                pos,
                mark.source,
                mark.approximate,
                color,
                edge,
            ));
            if mark.receivers > 1 {
                let (pos, count) = (pos + egui::vec2(0.0, 12.0), mark.receivers.to_string());
                shapes.extend(map_layers::text_shape(
                    painter,
                    pos,
                    &count,
                    9.0,
                    map.compass_text,
                ));
            }
        }
        shapes
    });
    painter.extend(state.heard_shapes.value().iter().cloned());

    let Some(pointer) = scene.pointer else {
        return;
    };
    let near = |place: &[f64; 2]| (scene.view.place(*place) - pointer).length() < 7.0;
    let mut under = marks.iter().zip(places).rev();
    let Some((mark, _)) = under.find(|(_, place)| near(place)) else {
        return;
    };
    let (now, unit) = (app.feeds.clock.now().unix, &app.config.distance_unit);
    response.clone().on_hover_ui_at_pointer(|ui| {
        for &row in mark.rows.iter().take(HEARD_TIP_LINES) {
            let row = &hearing.rows[row];
            ui.label(hearing_view::row_text(row, now, unit, scene.lang));
        }
        let more = mark.rows.len().saturating_sub(HEARD_TIP_LINES);
        if more > 0 {
            ui.label(Msg::new(key::HEARING_MORE).arg("n", more).text(scene.lang));
        }
    });
}

/// Pasek narzędzi mapy: Grayline, azymut DX, widok i warstwy. Zawija się, więc nie wymusza
/// szerokości większej niż kafelek; przycisk odpinania jest przypięty w prawym górnym rogu
/// w zarezerwowanym pasie (bez osobnego wiersza).
fn toolbar(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    scene: &Scene,
    (day_of_year, utc_hours): (u32, f64),
) {
    let (lang, palette) = (scene.lang, &scene.palette);
    let (station, dx, route) = (scene.station, scene.dx, scene.route);
    let docked = !app.views.panel_world_map.floating;
    let toolbar_area = ui.available_rect_before_wrap();
    let undock_reserve = if docked { 28.0 } else { 0.0 };
    let toolbar_rect = egui::Rect::from_min_max(
        toolbar_area.min,
        egui::pos2(
            (toolbar_area.max.x - undock_reserve).max(toolbar_area.min.x + 1.0),
            toolbar_area.max.y,
        ),
    );
    if docked {
        let button_rect = egui::Rect::from_min_size(
            egui::pos2(toolbar_area.max.x - 26.0, toolbar_area.min.y),
            egui::vec2(24.0, 24.0),
        );
        let clicked = ui
            .scope_builder(egui::UiBuilder::new().max_rect(button_rect), |ui| {
                undock_button(ui, palette, tr(key::WINDOW_POPOUT_TOOLTIP, lang)).clicked()
            })
            .inner;
        if clicked {
            app.popout_tile("world_map");
        }
    }
    let toolbar = ui.scope_builder(egui::UiBuilder::new().max_rect(toolbar_rect), |ui| {
        ui.horizontal_wrapped(|ui| {
            view_switch(app, ui);
            ui.separator();
            ui.label(
                egui::RichText::new(format!("{}:", tr(key::GEO_GRAYLINE, lang)))
                    .strong()
                    .size(11.0)
                    .color(palette.accent),
            );
            let light = station.map(|at| calculate_solar_position(at, day_of_year, utc_hours));
            match light {
                None => {
                    let text = match app.config.world_map.view {
                        MapKind::World => key::MAP_NO_LOCATOR,
                        MapKind::Azimuthal => key::MAP_AZIMUTHAL_NO_LOCATOR,
                    };
                    ui.label(tr(text, lang));
                    let settings = ui.small_button(tr(key::WIZARD_SETUP_STATION, lang));
                    if settings.clicked() {
                        app.gui.chrome.show_welcome_wizard = true;
                        app.gui.chrome.wizard_tab = 0;
                    }
                }
                Some(solar) if solar.is_grayline => {
                    ui.colored_label(
                        palette.success,
                        format!("● {}", tr(key::MAP_MY_IN_GRAYLINE, lang)),
                    );
                }
                Some(solar) if solar.elevation > 0.0 => {
                    let text = tr(key::MAP_DAY, lang);
                    icon_label(ui, MapIcon::Sun, palette.text_primary, text);
                }
                Some(_) => {
                    icon_label(ui, MapIcon::Moon, palette.accent, tr(key::MAP_NIGHT, lang));
                }
            }

            if let Some(dx) = dx {
                ui.separator();
                if let Some(route) = route {
                    let bearing = format!("{:.0}", route.short_deg);
                    let unit = &app.config.distance_unit;
                    let text = Msg::new(key::MAP_DX_AZIMUTH)
                        .arg("dist", distance_text(route.short_km, unit))
                        .arg("bearing", &bearing)
                        .text(lang);
                    ui.label(egui::RichText::new(text).strong().size(11.0));
                    let rotate = Msg::new(key::QSO_ROTATE_BEARING).arg("bearing", bearing);
                    if ui
                        .small_button(rotate.text(lang))
                        .on_hover_text(tr(key::MAP_ROTOR_TOOLTIP, lang))
                        .clicked()
                    {
                        app.rotate_antenna_to(route.short_deg as f32);
                    }
                }
                if calculate_solar_position(dx, day_of_year, utc_hours).is_grayline {
                    ui.colored_label(
                        palette.success,
                        format!("● {}", tr(key::MAP_DX_IN_GRAYLINE, lang)),
                    );
                }
            }

            ui.separator();
            let (color, state) = (palette.text_muted, &mut app.world_map);
            let beam = tr(key::MAP_BEAM_LOBE, lang);
            icon_checkbox(ui, MapIcon::Beam, color, &mut state.show_beam_lobe, beam);
            if state.show_beam_lobe {
                beam_width(app, ui);
            }
            let (compass, state) = (tr(key::MAP_COMPASS, lang), &mut app.world_map);
            icon_checkbox(
                ui,
                MapIcon::Compass,
                color,
                &mut state.show_compass,
                compass,
            );
            ui.checkbox(&mut state.show_grid, tr(key::MAP_LOCATOR_GRID, lang));
            let heard = &mut app.config.world_map.heard;
            if ui.checkbox(heard, tr(key::MAP_HEARD, lang)).changed() {
                app.save_station_config();
            }
            if app.config.world_map.heard {
                hearing_view::map_controls(app, ui);
            }
            ui.separator();
            map_squares::controls(app, ui);
            ui.separator();
            let spots = tr(key::MAP_SPOTS_ON_MAP, lang);
            ui.label(
                egui::RichText::new(format!("{spots}: {}", app.cluster.spots.len()))
                    .size(10.0)
                    .color(palette.text_muted),
            );
            if app.contest_spots().is_some() {
                legend(ui, true, lang, 10.0);
            }
        });
    });
    // Płótno zaczyna się pod paskiem (także gdy przycisk odpinania jest wyższy od paska).
    let toolbar_bottom = toolbar
        .response
        .rect
        .bottom()
        .max(toolbar_area.min.y + if docked { 24.0 } else { 0.0 });
    ui.advance_cursor_after_rect(egui::Rect::from_min_max(
        toolbar_area.min,
        egui::pos2(toolbar_area.max.x, toolbar_bottom),
    ));
}

/// Przełącznik widoku mapy, zapamiętany w ustawieniach.
fn view_switch(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    for (kind, text) in [
        (MapKind::World, key::MAP_VIEW_WORLD),
        (MapKind::Azimuthal, key::MAP_VIEW_AZIMUTHAL),
    ] {
        let chosen = &mut app.config.world_map.view;
        if ui.selectable_value(chosen, kind, tr(text, lang)).changed() {
            app.save_station_config();
        }
    }
}

/// Szerokość wiązki w stopniach, zapamiętana w ustawieniach.
fn beam_width(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut width = app.config.world_map.beam_width();
    let edit = egui::DragValue::new(&mut width)
        .range(WorldMapSettings::BEAM_WIDTHS)
        .speed(1.0)
        .fixed_decimals(0)
        .suffix("°");
    let name = tr(key::MAP_BEAM_WIDTH, lang);
    let edit = a11y::named(ui.add(edit).on_hover_text(name), name);
    if edit.changed() {
        app.config.world_map.beamwidth_deg = width;
    }
    if edit.drag_stopped() || edit.lost_focus() {
        app.save_station_config();
    }
}

/// Płótno mapy pod paskiem: przybliżanie, przesuwanie i widok tej klatki. Zajmuje całą
/// dostępną przestrzeń, a mapa jest na nim wyśrodkowana.
fn canvas(app: &mut SpLogApp, ui: &mut egui::Ui, scene: &mut Scene) -> egui::Response {
    let avail = ui.available_size();
    let canvas_size = egui::vec2(
        if avail.x.is_finite() { avail.x } else { 640.0 },
        if avail.y.is_finite() { avail.y } else { 320.0 },
    )
    .max(egui::vec2(1.0, 1.0));

    let id = ui.id().with("world_map_state");
    let mut state = ui.data_mut(|d| d.get_temp::<MapState>(id).unwrap_or_default());
    let (response, _) = ui.allocate_painter(canvas_size, egui::Sense::click_and_drag());
    let canvas = response.rect;
    let rect = fit_map_rect(canvas, &scene.view.projection);

    state.zoom = if state.zoom.is_finite() {
        state.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        MIN_ZOOM
    };
    if response.dragged() && rect.width() > 0.0 && rect.height() > 0.0 {
        let delta = response.drag_delta();
        state.pan += egui::vec2(delta.x / rect.width(), delta.y / rect.height());
    }
    let scroll = crate::gui::wheel::smooth_scroll(ui, id, &response);
    if scroll != 0.0 {
        state.zoom = (state.zoom + scroll * 0.001).clamp(MIN_ZOOM, MAX_ZOOM);
    }

    // Tło oceanu wypełnia całe płótno. Ścisły `clip_rect`: nic nie wystaje poza kafelek.
    let ocean = scene.palette.map.ocean;
    ui.painter_at(canvas).rect_filled(canvas, 4.0, ocean);

    // Przyciski przybliżania: w pionie przy dolnej krawędzi; na niskim płótnie w poziomie;
    // na bardzo małym kafelku ukryte (kółko myszy nadal działa).
    if canvas.width().min(canvas.height()) >= ZOOM_BUTTONS_MIN_CANVAS {
        let vertical = canvas.height() >= 150.0;
        let (offset, size) = if vertical {
            (egui::vec2(10.0, -70.0), egui::vec2(30.0, 60.0))
        } else {
            (egui::vec2(10.0, -30.0), egui::vec2(66.0, 24.0))
        };
        let zoom_rect = egui::Rect::from_min_size(canvas.left_bottom() + offset, size);
        ui.scope_builder(egui::UiBuilder::new().max_rect(zoom_rect), |ui| {
            let mut buttons = |ui: &mut egui::Ui| {
                for (sign, name, step) in
                    [("+", key::MAP_ZOOM_IN, 0.5), ("-", key::MAP_ZOOM_OUT, -0.5)]
                {
                    let button = a11y::named(ui.button(sign), tr(name, scene.lang));
                    if button.clicked() {
                        state.zoom = (state.zoom + step).clamp(MIN_ZOOM, MAX_ZOOM);
                    }
                }
            };
            if vertical {
                ui.vertical(&mut buttons);
            } else {
                ui.horizontal(&mut buttons);
            }
        });
    }

    // Przesunięcie zawsze mieści się w aktualnym płótnie; przy zoom 1.0 mapa jest na środku.
    state.pan = clamp_pan(state.pan, state.zoom, canvas, rect);
    ui.data_mut(|d| d.insert_temp(id, state));
    scene.canvas = canvas;
    scene.view.rect = rect;
    scene.view.zoom = state.zoom;
    scene.view.pan = state.pan * rect.size();
    app.world_map.last_canvas = Some(canvas);
    app.world_map.last_map_rect = Some(rect);
    app.world_map.last_view = Some(scene.view);
    response
}

/// F-03: warstwa bazowa powstaje tylko po zmianie widoku, kolorów motywu, siatki lokatorów,
/// jednostki, języka lub skali; w pozostałych klatkach idzie z pamięci.
fn draw_base(app: &mut SpLogApp, ui: &egui::Ui, painter: &egui::Painter, scene: &Scene) {
    let (view, map, state) = (&scene.view, scene.palette.map, &mut app.world_map);
    let unit = distance_unit(&app.config.distance_unit);
    (state.surface).refresh(view.projection, || MapSurface::new(&view.projection));
    let key = MapBaseKey {
        view: *view,
        colors: map,
        show_grid: state.show_grid,
        pixels_per_point: ui.ctx().pixels_per_point(),
        unit,
        language: scene.lang,
    };
    let surface = state.surface.value();
    state.base_layer.refresh(key, || {
        let text = (unit, scene.lang);
        map_layers::base_shapes(painter, view, surface, map, key.show_grid, text)
    });
    painter.extend(state.base_layer.value().iter().cloned());
}

/// Jednostka z ustawień jako stały napis (klucz pamięci bez alokacji).
fn distance_unit(unit: &str) -> &'static str {
    match unit {
        "mi" => "mi",
        "nmi" => "nmi",
        _ => "km",
    }
}

/// Podpis w ramce obok znaku na mapie.
fn tip(painter: &egui::Painter, scene: &Scene, area: egui::Rect, color: egui::Color32, text: &str) {
    painter.rect_filled(area, 3.0, scene.palette.map.ocean.alpha(235));
    let frame = egui::Stroke::new(1.0_f32, color);
    painter.rect_stroke(area, 3.0, frame, egui::StrokeKind::Inside);
    painter.text(
        area.left_center() + egui::vec2(4.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(9.0),
        color,
    );
}

/// Spoty na mapie; zwraca pozycję na liście spotu pod kursorem. Miejsca na mapie są liczone
/// tylko po zmianie listy albo projekcji.
fn draw_spots(
    app: &mut SpLogApp,
    painter: &egui::Painter,
    scene: &Scene,
    response: &egui::Response,
) -> Option<usize> {
    let (map, projection) = (scene.palette.map, scene.view.projection);
    // W zawodach symbol i kolor statusu zawodów zamiast trójkąta w kolorze pasma.
    let in_contest = app.contest_spots().is_some();
    if in_contest {
        app.refresh_spot_statuses();
    }
    let spots = &app.cluster.spots;
    (app.world_map.spot_places).refresh((spots.version(), projection), || {
        let place = |[lat, lon]: [f64; 2]| projection.plane(Coordinates::new(lat, lon));
        spots.iter().map(|spot| spot.coords.map(place)).collect()
    });
    let mut hovered = None;
    let places = app.world_map.spot_places.value();
    for (index, (spot, place)) in spots.iter().zip(places).enumerate() {
        let Some(pos) = place.map(|at| scene.view.place(at)) else {
            continue;
        };
        let mark = in_contest.then(|| app.listed_rating(index).mark());
        let color = mark.map_or_else(
            || scene.palette.band_color(&spot.band),
            |mark| mark.color(&scene.palette),
        );
        if let Some(mark) = mark {
            painter.text(
                pos,
                egui::Align2::CENTER_CENTER,
                mark.suffix().trim_start(),
                egui::FontId::proportional(11.0),
                color,
            );
        } else {
            let triangle = vec![
                pos + egui::vec2(0.0, -4.5),
                pos + egui::vec2(-4.0, 3.5),
                pos + egui::vec2(4.0, 3.5),
            ];
            let edge = egui::Stroke::new(1.0_f32, map.ocean.alpha(180));
            painter.add(egui::Shape::convex_polygon(triangle, color, edge));
        }
        let near = |at: egui::Pos2| (at - pos).length() < 7.0;
        if !scene.pointer.is_some_and(near) {
            continue;
        }
        hovered = Some(index);
        if !in_contest {
            let area =
                egui::Rect::from_min_size(pos + egui::vec2(8.0, -16.0), egui::vec2(110.0, 26.0));
            let khz = spot.frequency_khz;
            let text = format!("{} ({khz:.1})\n{}", spot.dx_call, spot.band);
            tip(painter, scene, area, color, &text);
        }
    }
    if let Some(index) = hovered.filter(|_| in_contest) {
        response.clone().on_hover_ui_at_pointer(|ui| {
            for line in spot_tooltip(app, &app.cluster.spots[index], app.listed_rating(index)) {
                ui.label(line);
            }
        });
    }
    hovered
}

/// Stacje z listy „Gdzie teraz zawołać?”: pierścień i numer z listy, zaznaczona ma grubszy.
/// Stacje z jednego kraju stoją w tym samym miejscu, więc mają wspólny pierścień.
fn draw_advice(advice: &[AdviceMark], painter: &egui::Painter, scene: &Scene) {
    let mut rings: Vec<(egui::Pos2, String, bool)> = Vec::new();
    for &(number, [lat, lon], selected) in advice {
        let place = scene.view.projection.plane(Coordinates::new(lat, lon));
        let pos = scene.view.place(place);
        match rings.iter_mut().find(|(at, ..)| (*at - pos).length() < 2.0) {
            Some((_, numbers, chosen)) => {
                numbers.push_str(", ");
                numbers.push_str(&number.to_string());
                *chosen |= selected;
            }
            None => rings.push((pos, number.to_string(), selected)),
        }
    }
    let color = scene.palette.accent;
    for (pos, numbers, selected) in rings {
        let width = if selected { 3.0_f32 } else { 1.5 };
        painter.circle_stroke(pos, 10.0, egui::Stroke::new(width, color));
        let at = pos + egui::vec2(12.0, 8.0);
        let font = egui::FontId::proportional(11.0);
        painter.text(at, egui::Align2::LEFT_CENTER, numbers, font, color);
    }
}

/// QSO markers: one per locator (cached per log revision), drawn only when visible and not
/// already covered by a marker of the same colour in the same 2-pixel cell.
/// H-17: znaczniki z pełnego dziennika, także przy aktywnym filtrze zaawansowanym.
fn draw_markers(app: &mut SpLogApp, painter: &egui::Painter, scene: &Scene) {
    let (map, projection) = (scene.palette.map, scene.view.projection);
    let (journal, revision) = (&app.active_journal.id, app.log_view.log_revision);
    let state = &mut app.world_map;
    state.refresh_markers(journal, revision, app.log.index.as_ref());
    let markers = &state.markers;
    let key = (state.markers_key.clone(), projection);
    state.marker_places.refresh(key, || {
        let place = |m: &QsoMarker| projection.plane(Coordinates::new(m.latitude, m.longitude));
        markers.iter().map(place).collect()
    });
    let visible_area = scene.canvas.expand(4.0);
    let mut drawn_cells = std::collections::HashSet::new();
    let mut marker_mesh = egui::epaint::Mesh::default();
    let outline = map.ocean.alpha(150);
    let mut hovered: Option<(egui::Pos2, egui::Color32, &str)> = None;
    for (marker, place) in markers.iter().zip(state.marker_places.value()) {
        let pos = scene.view.place(*place);
        if !visible_area.contains(pos) {
            continue;
        }
        let color = if marker.confirmed {
            map.qso_marker_confirmed
        } else {
            map.qso_marker
        };
        let cell = ((pos.x * 0.5) as i32, (pos.y * 0.5) as i32, marker.confirmed);
        if drawn_cells.insert(cell) {
            push_dot(&mut marker_mesh, pos, 4.0, outline);
            push_dot(&mut marker_mesh, pos, 2.5, color);
        }
        let near = |at: egui::Pos2| (at - pos).length() < 5.0;
        if hovered.is_none() && scene.pointer.is_some_and(near) {
            hovered = Some((pos, color, &marker.callsign));
        }
    }
    painter.add(egui::Shape::mesh(marker_mesh));
    if let Some((pos, color, callsign)) = hovered {
        let area = egui::Rect::from_min_size(pos + egui::vec2(6.0, -12.0), egui::vec2(90.0, 16.0));
        tip(painter, scene, area, color, &format!("QSO: {callsign}"));
    }
}

/// Znak stacji z podpisem.
fn draw_station(
    painter: &egui::Painter,
    pos: egui::Pos2,
    color: egui::Color32,
    ring: egui::Color32,
    label: Option<String>,
) {
    painter.circle_filled(pos, 6.0, color);
    painter.circle_stroke(pos, 9.0, egui::Stroke::new(1.5_f32, ring));
    if let Some(label) = label {
        painter.text(
            pos + egui::vec2(10.0, -5.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(10.0),
            color,
        );
    }
}

/// Wiązka, obie drogi do korespondenta i znaki obu stacji.
fn draw_stations(app: &mut SpLogApp, painter: &egui::Painter, scene: &Scene) {
    let (palette, projection) = (&scene.palette, scene.view.projection);
    let state = &mut app.world_map;
    let bearing = beam_azimuth(
        &app.cat.rotor_state,
        scene.route.map(|route| route.short_deg as f32),
    );
    if let Some((station, bearing)) = scene.station.zip(bearing)
        && state.show_beam_lobe
    {
        let (bearing, width) = (
            f64::from(bearing),
            f64::from(app.config.world_map.beam_width()),
        );
        let key = (station, bearing, width, projection);
        (state.beam).refresh(key, || BeamPlane::new(&projection, station, bearing, width));
        let clip = scene.canvas.intersect(scene.view.bounds());
        let painter = painter.with_clip_rect(clip);
        let measured = scene.antenna.is_some();
        (state.beam.value()).draw(&painter, &scene.view, palette, measured);
    }
    if let (Some(from), Some(to), Some(route)) = (scene.station, scene.dx, &scene.route) {
        (state.route).refresh((from, to, projection), || {
            RoutePlane::new(&projection, from, route)
        });
        let text = (app.config.distance_unit.as_str(), scene.lang);
        (state.route.value()).draw(painter, &scene.view, palette, route, text);
    }
    let ring = palette.text_primary;
    if let Some(station) = scene.station {
        let label = home_label(&app.config.station.callsign, &app.config.station.gridsquare);
        let pos = scene.view.pos(station);
        draw_station(painter, pos, palette.accent, ring, label);
    }
    if let Some(dx) = scene.dx {
        let label = match app.entry.callsign.as_str() {
            "" => "DX",
            callsign => callsign,
        };
        let pos = scene.view.pos(dx);
        draw_station(painter, pos, palette.danger, ring, Some(label.to_string()));
    }
}

/// Tarcza kompasu: kierunek anteny z rotora i kierunek na korespondenta to dwa różne znaki.
fn draw_compass(painter: &egui::Painter, scene: &Scene, (center, radius): (egui::Pos2, f32)) {
    let (palette, map) = (&scene.palette, scene.palette.map);
    painter.circle_filled(center, radius, map.ocean.alpha(220));
    let ring = egui::Stroke::new(1.5_f32, map.compass_ring);
    painter.circle_stroke(center, radius, ring);
    let inner = egui::Stroke::new(0.8_f32, map.graticule);
    painter.circle_stroke(center, radius * 0.65, inner);

    let letters = radius * 0.8;
    for (letter, x, y, color) in [
        ("N", 0.0, -1.0, palette.danger),
        ("E", 1.0, 0.0, map.compass_text),
        ("S", 0.0, 1.0, map.compass_text),
        ("W", -1.0, 0.0, map.compass_text),
    ] {
        painter.text(
            center + egui::vec2(x, y) * letters,
            egui::Align2::CENTER_CENTER,
            letter,
            egui::FontId::proportional(10.0),
            color,
        );
    }

    let pointers = scene.pointers();
    for (pointer, bearing) in &pointers {
        let turn = bearing.to_radians();
        let out = egui::vec2(turn.sin(), -turn.cos());
        if *pointer == Pointer::Antenna {
            let needle = egui::Stroke::new(2.5_f32, palette.accent);
            painter.line_segment([center, center + out * (radius - 10.0)], needle);
            painter.circle_filled(center, 4.0, palette.accent);
        }
        pointer.draw(painter, center + out * (radius - 2.0), *bearing, palette);
    }
    // Odczyt cyfrowy: antena, a bez rotora kierunek na korespondenta.
    if let Some((pointer, bearing)) = pointers.first() {
        painter.text(
            center + egui::vec2(0.0, radius * 0.33),
            egui::Align2::CENTER_CENTER,
            format!("{bearing:.0}°"),
            egui::FontId::monospace(10.0),
            pointer.color(palette),
        );
    }
}

/// Opis mapy dla czytnika ekranu: widok, stacja, obie drogi, antena i liczba spotów.
fn summary(app: &SpLogApp, advice: &[AdviceMark], scene: &Scene) -> String {
    let lang = scene.lang;
    let view = match scene.view.projection {
        MapProjection::World => key::MAP_VIEW_WORLD,
        MapProjection::Azimuthal(_) => key::MAP_VIEW_AZIMUTHAL,
    };
    let canvas = Msg::new(key::A11Y_MAP_CANVAS)
        .arg("view", tr(view, lang))
        .arg("spots", app.cluster.spots.len())
        .text(lang);
    let station = &app.config.station;
    let mut parts = vec![canvas];
    parts.extend(home_label(&station.callsign, &station.gridsquare));
    if let Some(route) = scene.route {
        parts.push(app.entry.callsign.clone());
        parts.extend(map_layers::route_texts(
            &route,
            &app.config.distance_unit,
            lang,
        ));
    }
    let antenna = scene.antenna;
    parts.extend(antenna.map(|bearing| Pointer::Antenna.text(bearing, lang)));
    if !advice.is_empty() {
        let list = &app.cluster.advice.list;
        let calls = (advice.iter()).map(|(number, ..)| list[number - 1].spot.dx_call.as_str());
        let calls: Vec<&str> = calls.collect();
        parts.push(format!(
            "{} {}",
            tr(key::ADVICE_TITLE, lang),
            calls.join(", ")
        ));
    }
    parts.extend(map_squares::summary(app));
    parts.push(tr(key::MAP_CARD_HINT, lang).to_string());
    parts.retain(|part| !part.is_empty());
    parts.join(". ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: f32, height: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(13.0, 27.0), egui::vec2(width, height))
    }

    fn contains(outer: egui::Rect, inner: egui::Rect) -> bool {
        outer.expand(1e-3).contains_rect(inner)
    }

    #[test]
    fn projection_rect_is_two_to_one_centered_and_inside_every_canvas() {
        for (w, h) in [
            (300.0, 600.0),
            (1200.0, 260.0),
            (320.0, 200.0),
            (1920.0, 1080.0),
            (400.0, 200.0),
            (1.0, 1.0),
            (0.0, 0.0),
        ] {
            let c = canvas(w, h);
            let map = fit_map_rect(c, &MapProjection::World);
            assert!(contains(c, map), "{w}x{h}: mapa w płótnie");
            if w > 1.0 {
                assert!((map.width() / map.height() - 2.0).abs() < 1e-3, "{w}x{h}");
            }
            assert!((map.center().x - c.center().x).abs() < 1e-3);
            assert!((map.center().y - c.center().y).abs() < 1e-3);
            // Wypełnia płótno w jednym z wymiarów (brak niepotrzebnych pustych pasów).
            assert!(
                (map.width() - c.width()).abs() < 1e-3 || (map.height() - c.height()).abs() < 1e-3,
                "{w}x{h}"
            );
        }
    }

    #[test]
    fn pan_is_clamped_and_resets_to_center_at_zoom_one() {
        let c = canvas(800.0, 400.0);
        let map = fit_map_rect(c, &MapProjection::World);
        let wild = egui::vec2(9.0, -9.0);
        assert_eq!(clamp_pan(wild, 1.0, c, map), egui::Vec2::ZERO);
        assert_eq!(clamp_pan(wild, f32::NAN, c, map), egui::Vec2::ZERO);
        assert_eq!(
            clamp_pan(egui::vec2(f32::NAN, 0.2), 3.0, c, map),
            egui::Vec2::ZERO
        );
        // Przy zoom 3 przybliżona mapa (2400x1200) pokrywa płótno: pan <= (2400-800)/2/800 = 1.0.
        let limited = clamp_pan(wild, 3.0, c, map);
        assert!((limited.x - 1.0).abs() < 1e-4, "{limited:?}");
        assert!((limited.y + 1.0).abs() < 1e-4, "{limited:?}");
        let ok = egui::vec2(0.3, -0.2);
        assert_eq!(clamp_pan(ok, 3.0, c, map), ok);
    }

    #[test]
    fn pan_stays_in_frame_after_the_tile_is_resized() {
        let big = canvas(1600.0, 800.0);
        let small = canvas(320.0, 200.0);
        let mut pan = egui::vec2(1.2, 0.7);
        pan = clamp_pan(pan, 3.0, big, fit_map_rect(big, &MapProjection::World));
        let map = fit_map_rect(small, &MapProjection::World);
        let after = clamp_pan(pan, 3.0, small, map);
        // Przesunięta mapa nadal pokrywa płótno w obu osiach.
        let left = map.center().x + after.x * map.width() - map.width() * 3.0 / 2.0;
        let right = map.center().x + after.x * map.width() + map.width() * 3.0 / 2.0;
        assert!(left <= small.left() + 1e-2 && right >= small.right() - 1e-2);
        let top = map.center().y + after.y * map.height() - map.height() * 3.0 / 2.0;
        let bottom = map.center().y + after.y * map.height() + map.height() * 3.0 / 2.0;
        assert!(top <= small.top() + 1e-2 && bottom >= small.bottom() - 1e-2);
        // Powrót do zoom 1.0 = idealnie na środku.
        assert_eq!(
            clamp_pan(after, 1.0, small, map),
            egui::Vec2::ZERO,
            "zoom 1.0 centruje mapę"
        );
    }

    #[test]
    fn compass_scales_with_canvas_and_stays_inside() {
        assert_eq!(compass_radius(canvas(320.0, 120.0)), None);
        assert_eq!(compass_radius(canvas(149.0, 900.0)), None);
        let mut previous = 0.0;
        for side in [150.0_f32, 250.0, 330.0, 600.0, 2000.0] {
            let c = canvas(side * 2.0, side);
            let radius = compass_radius(c).expect("kompas widoczny");
            assert!((26.0..=48.0).contains(&radius), "{side}: {radius}");
            assert!(radius >= previous);
            previous = radius;
            let center = compass_center(c, radius);
            let disc = egui::Rect::from_center_size(center, egui::Vec2::splat(radius * 2.0));
            assert!(contains(c, disc), "{side}: tarcza w płótnie");
            // Tarcza nie zasłania więcej niż ułamek mniejszego boku.
            assert!(radius * 2.0 <= side * 0.5, "{side}");
        }
    }
}
