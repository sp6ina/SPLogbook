// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Warstwy mapy świata. Każda dostaje widok ([`MapView`]) i działa tak samo na mapie
//! prostokątnej i azymutalnej. Dane po projekcji trzyma pamięć `Kept`; klatka je tylko rysuje.

use crate::core::geo::{Coordinates, calculate_distance_km, distance_text};
use crate::core::hearing::HeardSource;
use crate::core::hearing::map::{SECTOR_DEG, sector_azimuth};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::map_projection::{
    Edges, HALF_CIRCUMFERENCE_KM, MapProjection, PlaneMesh, Route, SurfaceMesh, destination, path,
    sector, sector_outline,
};
use crate::gui::map_data;
use crate::gui::map_view::MapView;
use crate::gui::theme::{ColorExt, MapColors, Palette};
use eframe::egui;

type PlaneLine = Vec<[f64; 2]>;

/// Zasięg wiązki na mapie. To znak kierunku i szerokości, a nie zasięg łączności.
const BEAM_REACH_KM: f64 = 5000.0;

/// Lądy, jeziora i linia brzegowa po projekcji.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MapSurface {
    pub land: PlaneMesh,
    pub holes: PlaneMesh,
    pub coast: Vec<PlaneLine>,
}

impl MapSurface {
    #[must_use]
    pub fn new(projection: &MapProjection) -> Self {
        let geometry = map_data::land();
        let vertices: Vec<(Coordinates, f32)> = (geometry.vertices.iter())
            .map(|[lon, lat]| (Coordinates::new(f64::from(*lat), f64::from(*lon)), 1.0))
            .collect();
        let mesh = |indices: &[u32]| {
            let surface = SurfaceMesh {
                vertices: vertices.clone(),
                triangles: indices.as_chunks::<3>().0.to_vec(),
            };
            projection.mesh(&surface, Edges::Chart)
        };
        let mut coast = Vec::new();
        for &(start, len, _hole) in &geometry.rings {
            let ring = &vertices[start..start + len];
            let mut run = vec![ring[0].0];
            for (next, _) in ring[1..].iter().chain(&ring[..1]) {
                if is_cut(run[run.len() - 1], *next) {
                    coast.extend(projection.trace(&run));
                    run.clear();
                }
                run.push(*next);
            }
            coast.extend(projection.trace(&run));
        }
        Self {
            land: mesh(&geometry.land),
            holes: mesh(&geometry.holes),
            coast,
        }
    }
}

/// Krawędź, która jest tylko cięciem danych na ±180° albo na biegunie, a nie brzegiem.
fn is_cut(a: Coordinates, b: Coordinates) -> bool {
    let on_date_line = |p: Coordinates| p.longitude.abs() > 179.98;
    let at_pole = |p: Coordinates| p.latitude.abs() > 89.9;
    (on_date_line(a) && on_date_line(b)) || (at_pole(a) && at_pole(b))
}

/// Tekst wyśrodkowany w `pos`, jako kształt.
pub(crate) fn text_shape(
    painter: &egui::Painter,
    pos: egui::Pos2,
    label: &str,
    size: f32,
    color: egui::Color32,
) -> Option<egui::Shape> {
    let font = egui::FontId::proportional(size);
    let galley = painter.layout_no_wrap(label.to_string(), font, color);
    let anchored = egui::Align2::CENTER_CENTER.anchor_size(pos, galley.size());
    (!galley.is_empty()).then(|| egui::Shape::galley(anchored.min, galley, color))
}

fn parallel(lat: f64) -> Vec<Coordinates> {
    let lons = (-180..=180).step_by(5);
    lons.map(|lon| Coordinates::new(lat, f64::from(lon)))
        .collect()
}

fn meridian(lon: f64, reach: i32) -> Vec<Coordinates> {
    let lats = (-reach..=reach).step_by(5);
    lats.map(|lat| Coordinates::new(f64::from(lat), lon))
        .collect()
}

const OCEANS: [(&str, f64, f64); 5] = [
    ("PACIFIC OCEAN", 0.0, -140.0),
    ("NORTH ATLANTIC", 25.0, -38.0),
    ("SOUTH ATLANTIC", -25.0, -20.0),
    ("INDIAN OCEAN", -15.0, 75.0),
    ("ARCTIC OCEAN", 82.0, 0.0),
];

const CONTINENTS: [(Key, f64, f64); 7] = [
    (key::AWARDS_CONTINENT_EU, 63.0, 48.0),
    (key::AWARDS_CONTINENT_AS, 47.0, 92.0),
    (key::AWARDS_CONTINENT_AF, 10.0, 20.0),
    (key::AWARDS_CONTINENT_NA, 46.0, -102.0),
    (key::AWARDS_CONTINENT_SA, -11.0, -58.0),
    (key::AWARDS_CONTINENT_OC, -25.0, 134.0),
    (key::AWARDS_CONTINENT_AN, -80.0, 80.0),
];

/// Warstwa bazowa mapy jako lista kształtów (F-03): siatka geograficzna, lądy z linią brzegową,
/// nazwy oceanów i kontynentów, a na życzenie siatka pól Maidenhead. Na mapie azymutalnej także
/// okręgi odległości i azymuty. Zależy wyłącznie od klucza pamięci.
#[must_use]
pub fn base_shapes(
    painter: &egui::Painter,
    view: &MapView,
    surface: &MapSurface,
    map: MapColors,
    show_grid: bool,
    (unit, lang): (&str, Language),
) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    let line = |points: &[Coordinates], width: f32, color| {
        view.lines(points, egui::Stroke::new(width, color))
    };
    // Równik, południk zerowy, zwrotniki, koła podbiegunowe i południki co 60°.
    shapes.extend(line(&meridian(0.0, 90), 1.0, map.axis));
    shapes.extend(line(&parallel(0.0), 1.0, map.axis));
    for lon in [-120.0, -60.0, 60.0, 120.0] {
        shapes.extend(line(&meridian(lon, 85), 0.8, map.graticule));
    }
    for lat in [66.5, 23.5, -23.5, -66.5] {
        shapes.extend(line(&parallel(lat), 0.8, map.graticule));
    }
    for (name, lat, lon) in OCEANS {
        let pos = view.pos(Coordinates::new(lat, lon));
        shapes.extend(text_shape(painter, pos, name, 9.0, map.ocean_text));
    }

    // Lądy: Natural Earth 110m Land (Public Domain); dziury (np. Morze Kaspijskie) w kolorze
    // oceanu.
    shapes.push(view.mesh(&surface.land, |_| map.land));
    shapes.push(view.mesh(&surface.holes, |_| map.ocean));
    let coast = egui::Stroke::new(1.0_f32, map.coastline);
    shapes.extend(view.shown(&surface.coast, coast));
    for (name, lat, lon) in CONTINENTS {
        let pos = view.pos(Coordinates::new(lat, lon));
        shapes.extend(text_shape(
            painter,
            pos,
            tr(name, lang),
            11.0,
            map.compass_text,
        ));
    }

    if show_grid {
        shapes.extend(locator_grid(painter, view, map));
    }
    if let MapProjection::Azimuthal(_) = view.projection {
        shapes.extend(rings(painter, view, map, unit));
    }
    shapes
}

/// Siatka pól Maidenhead (AA..RR) z etykietami tam, gdzie pole jest dość duże na ekranie.
fn locator_grid(painter: &egui::Painter, view: &MapView, map: MapColors) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    let stroke = egui::Stroke::new(0.8_f32, map.locator_grid);
    for i in 0..=18 {
        let lon = -180.0 + f64::from(i) * 20.0;
        shapes.extend(view.lines(&meridian(lon, 90), stroke));
        shapes.extend(view.lines(&parallel(-90.0 + f64::from(i) * 10.0), stroke));
    }
    for lon_index in 0..18_usize {
        for lat_index in 0..18_usize {
            let lon = -180.0 + (lon_index as f64 + 0.5) * 20.0;
            let lat = -90.0 + (lat_index as f64 + 0.5) * 10.0;
            let at = |lat, lon| view.pos(Coordinates::new(lat, lon));
            let wide = (at(lat, lon - 9.9) - at(lat, lon + 9.9)).length();
            let high = (at(lat - 5.0, lon) - at(lat + 5.0, lon)).length();
            if wide >= 25.7 && high >= 12.0 {
                let name = map_data::maidenhead_field(lon_index, lat_index);
                let pos = at(lat, lon);
                shapes.extend(text_shape(painter, pos, &name, 10.0, map.locator_grid));
            }
        }
    }
    shapes
}

/// Odległość między okręgami w kilometrach: okrągła liczba w jednostce operatora.
fn ring_step_km(unit: &str) -> f64 {
    match unit {
        "mi" => 3000.0 / 0.621_371,
        "nmi" => 2500.0 / 0.539_957,
        _ => 5000.0,
    }
}

/// Najmniejszy bok mapy, przy którym mieszczą się podpisy okręgów i azymutów.
const RIM_LABELS_MIN: f32 = 180.0;

/// Okręgi odległości z podpisem i azymuty co 30° na obwodzie.
fn rings(painter: &egui::Painter, view: &MapView, map: MapColors, unit: &str) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    let (center, radius) = (view.bounds().center(), view.bounds().width() / 2.0);
    let labels = view.rect.width() >= RIM_LABELS_MIN;
    let thin = egui::Stroke::new(0.8_f32, map.graticule);
    let step = ring_step_km(unit);
    let mut km = step;
    while km < HALF_CIRCUMFERENCE_KM - step / 4.0 {
        let ring = radius * (km / HALF_CIRCUMFERENCE_KM) as f32;
        shapes.push(egui::Shape::circle_stroke(center, ring, thin));
        if labels {
            let pos = center + egui::vec2(0.0, ring);
            let label = distance_text(km, unit);
            shapes.extend(text_shape(painter, pos, &label, 9.0, map.compass_text));
        }
        km += step;
    }
    for bearing in (0..360_u16).step_by(30) {
        let turn = f32::from(bearing).to_radians();
        let out = egui::vec2(turn.sin(), -turn.cos());
        shapes.push(egui::Shape::line_segment(
            [center + out * (radius * 0.04), center + out * radius],
            thin,
        ));
        if labels {
            let pos = center + out * (radius + 11.0);
            let label = format!("{bearing}°");
            shapes.extend(text_shape(painter, pos, &label, 10.0, map.compass_text));
        }
    }
    let rim = egui::Stroke::new(1.5_f32, map.compass_ring);
    shapes.push(egui::Shape::circle_stroke(center, radius, rim));
    shapes
}

/// Cień nocy, linia zmierzchu i miejsca Słońca i Księżyca po projekcji.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NightPlane {
    pub shade: PlaneMesh,
    pub terminator: Vec<PlaneLine>,
    pub sun: [f64; 2],
    pub moon: [f64; 2],
}

impl NightPlane {
    /// Na mapie prostokątnej jedna siatka ze wspólnymi wierzchołkami: kolumny co 4°, wiersze to
    /// krzywe zenitalne 84°/90°/96°/108° i biegun nocy. Osobne wielokąty miałyby na łączeniach
    /// widoczne szwy. Na azymutalnej południki zbiegałyby się przy biegunie i antypodach w
    /// dziesiątki tysięcy trójkątów, więc cień jest liczony wprost na tarczy.
    #[must_use]
    pub fn new(projection: &MapProjection, sun: Coordinates) -> Self {
        const STEP_DEG: u32 = 4;
        const COLUMNS: u32 = 360 / STEP_DEG;
        let mut surface = SurfaceMesh::default();
        let mut terminator = Vec::new();
        for i in 0..=COLUMNS {
            let lon = f64::from(i * STEP_DEG) - 180.0;
            let column = map_data::night_column(lon, sun.latitude, sun.longitude);
            terminator.push(Coordinates::new(column[1], lon));
            for (lat, shade) in column.into_iter().zip(map_data::NIGHT_ALPHAS) {
                surface.vertices.push((Coordinates::new(lat, lon), shade));
            }
        }
        for i in 0..COLUMNS {
            for row in 0..4 {
                let (a, c) = (i * 5 + row, (i + 1) * 5 + row);
                surface.triangles.extend([[a, a + 1, c], [a + 1, c + 1, c]]);
            }
        }
        let moon = Coordinates::new(
            -sun.latitude,
            crate::core::map_projection::wrap_lon(sun.longitude + 180.0),
        );
        Self {
            shade: match projection {
                MapProjection::World => projection.mesh(&surface, Edges::Chart),
                MapProjection::Azimuthal(azimuthal) => azimuthal.disc(|at| {
                    let zenith = calculate_distance_km(at, sun) / HALF_CIRCUMFERENCE_KM * 180.0;
                    map_data::night_shade(zenith)
                }),
            },
            terminator: projection.trace(&terminator),
            sun: projection.plane(sun),
            moon: projection.plane(moon),
        }
    }

    #[must_use]
    pub fn shapes(&self, view: &MapView, map: MapColors) -> Vec<egui::Shape> {
        let mut shapes =
            vec![view.mesh(&self.shade, |shade| map.night_overlay.gamma_multiply(shade))];
        let glow = egui::Stroke::new(6.0_f32, map.terminator.alpha(60));
        shapes.extend(view.shown(&self.terminator, glow));
        let line = egui::Stroke::new(3.0_f32, map.terminator);
        shapes.extend(view.shown(&self.terminator, line));
        shapes
    }
}

/// Wiązka anteny po projekcji.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BeamPlane {
    area: PlaneMesh,
    outline: Vec<PlaneLine>,
    axis: Vec<PlaneLine>,
    back: Vec<PlaneLine>,
}

impl BeamPlane {
    /// Wycinek `width` stopni po powierzchni Ziemi, oś główna i krótki odcinek w stronę tyłu.
    #[must_use]
    pub fn new(projection: &MapProjection, from: Coordinates, bearing: f64, width: f64) -> Self {
        let area = sector(from, bearing, width, BEAM_REACH_KM);
        let outline = sector_outline(from, bearing, width, BEAM_REACH_KM);
        Self {
            area: projection.mesh(&area, Edges::Sphere),
            outline: projection.trace(&outline),
            axis: projection.trace(&path(from, bearing, BEAM_REACH_KM * 1.2)),
            back: projection.trace(&path(from, bearing + 180.0, BEAM_REACH_KM * 0.4)),
        }
    }

    /// `measured` = kierunek pochodzi z rotora. Inaczej to tylko kierunek na korespondenta,
    /// rysowany samym obrysem.
    pub fn draw(&self, painter: &egui::Painter, view: &MapView, palette: &Palette, measured: bool) {
        let stroke = |width: f32, color| egui::Stroke::new(width, color);
        painter.extend(view.shown(&self.outline, stroke(1.0, palette.map.beam_stroke)));
        if !measured {
            return;
        }
        painter.add(view.mesh(&self.area, |_| palette.map.beam_fill));
        painter.extend(view.shown(&self.axis, stroke(2.0, palette.success)));
        painter.extend(view.shown(&self.back, stroke(1.5, palette.text_muted)));
    }
}

/// Kierunek zaznaczony w tabeli „Kto mnie słyszy”: wycinek od stacji prawie do antypodów.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SectorPlane {
    area: PlaneMesh,
    outline: Vec<PlaneLine>,
}

impl SectorPlane {
    #[must_use]
    pub fn new(projection: &MapProjection, from: Coordinates, index: usize) -> Self {
        let (bearing, width) = (sector_azimuth(index), SECTOR_DEG);
        let reach = HALF_CIRCUMFERENCE_KM * 0.995;
        let area = sector(from, bearing, width, reach);
        let outline = sector_outline(from, bearing, width, reach);
        Self {
            area: projection.mesh(&area, Edges::Sphere),
            outline: projection.trace(&outline),
        }
    }

    pub fn draw(&self, painter: &egui::Painter, view: &MapView, palette: &Palette) {
        painter.add(view.mesh(&self.area, |_| palette.warning.alpha(28)));
        let outline = egui::Stroke::new(1.5_f32, palette.warning);
        painter.extend(view.shown(&self.outline, outline));
    }
}

/// Znak odbiorcy: kwadrat to PSK Reporter, romb to RBN. Pusty w środku = miejsce przybliżone.
pub fn heard_shape(
    center: egui::Pos2,
    source: HeardSource,
    approximate: bool,
    color: egui::Color32,
    edge: egui::Color32,
) -> egui::Shape {
    let corners = match source {
        HeardSource::PskReporter => [(-4.0, -4.0), (4.0, -4.0), (4.0, 4.0), (-4.0, 4.0)],
        HeardSource::Rbn => [(0.0, -6.0), (6.0, 0.0), (0.0, 6.0), (-6.0, 0.0)],
    };
    let points = corners.map(|(x, y)| center + egui::vec2(x, y)).to_vec();
    let (fill, stroke) = if approximate {
        (
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(2.0_f32, color),
        )
    } else {
        (color, egui::Stroke::new(1.0_f32, edge))
    };
    egui::Shape::convex_polygon(points, fill, stroke)
}

/// Droga krótka i długa po projekcji, z miejscami podpisów.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoutePlane {
    pub short: Vec<PlaneLine>,
    pub long: Vec<PlaneLine>,
    short_label: [f64; 2],
    long_label: [f64; 2],
}

impl RoutePlane {
    #[must_use]
    pub fn new(projection: &MapProjection, from: Coordinates, route: &Route) -> Self {
        let line = |bearing, km| projection.trace(&path(from, bearing, km));
        let label = |bearing, km| projection.plane(destination(from, bearing, km));
        Self {
            short: line(route.short_deg, route.short_km),
            long: line(route.long_deg, route.long_km),
            short_label: label(route.short_deg, route.short_km * 0.5),
            // W połowie drogi do krawędzi mapy azymutalnej.
            long_label: label(
                route.long_deg,
                route.long_km.min(HALF_CIRCUMFERENCE_KM) * 0.5,
            ),
        }
    }

    /// Krótka linią ciągłą, długa przerywaną; obie z azymutem i odległością.
    pub fn draw(
        &self,
        painter: &egui::Painter,
        view: &MapView,
        palette: &Palette,
        route: &Route,
        (unit, lang): (&str, Language),
    ) {
        let long = egui::Stroke::new(1.2_f32, palette.text_muted);
        for line in &self.long {
            let points: Vec<egui::Pos2> = line.iter().map(|at| view.place(*at)).collect();
            painter.extend(egui::Shape::dashed_line(&points, long, 7.0, 5.0));
        }
        painter.extend(view.shown(&self.short, egui::Stroke::new(1.8_f32, palette.success)));
        // Przy bliskim korespondencie podpis zasłoniłby obie stacje, a azymut jest w pasku mapy.
        let ends = |line: &PlaneLine| {
            let [first, .., last] = line.as_slice() else {
                return 0.0;
            };
            (view.place(*first) - view.place(*last)).length()
        };
        let far = self.short.len() > 1 || self.short.iter().any(|line| ends(line) > 80.0);
        let [short, long] = route_texts(route, unit, lang);
        boxed_text(painter, view.place(self.long_label), &long, palette);
        if far {
            boxed_text(painter, view.place(self.short_label), &short, palette);
        }
    }
}

/// Opisy obu dróg z azymutem i odległością: krótka, potem długa.
#[must_use]
pub fn route_texts(route: &Route, unit: &str, lang: Language) -> [String; 2] {
    let text = |label, bearing: f64, km| {
        Msg::new(label)
            .arg("bearing", format!("{bearing:.0}"))
            .arg("distance", distance_text(km, unit))
            .text(lang)
    };
    [
        text(key::MAP_PATH_SHORT, route.short_deg, route.short_km),
        text(key::MAP_PATH_LONG, route.long_deg, route.long_km),
    ]
}

/// Podpis na tle, żeby był czytelny nad lądem i nad nocą.
fn boxed_text(painter: &egui::Painter, pos: egui::Pos2, label: &str, palette: &Palette) {
    let font = egui::FontId::proportional(10.0);
    let galley = painter.layout_no_wrap(label.to_string(), font, palette.map.compass_text);
    let rect = egui::Align2::CENTER_CENTER.anchor_size(pos, galley.size());
    painter.rect_filled(rect.expand(2.0), 3.0, palette.map.ocean.alpha(205));
    painter.galley(rect.min, galley, palette.map.compass_text);
}

/// Dwa różne znaki kierunku: wypełniony trójkąt to antena według rotora, pusty okrąg to
/// kierunek na korespondenta. Różnią się kształtem, nie tylko kolorem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    Antenna,
    Correspondent,
}

impl Pointer {
    #[must_use]
    pub const fn color(self, palette: &Palette) -> egui::Color32 {
        match self {
            Self::Antenna => palette.accent,
            Self::Correspondent => palette.danger,
        }
    }

    /// Znak w `pos`; trójkąt wskazuje kierunek `bearing`.
    pub fn draw(self, painter: &egui::Painter, pos: egui::Pos2, bearing: f32, palette: &Palette) {
        let color = self.color(palette);
        match self {
            Self::Antenna => {
                let turn = bearing.to_radians();
                let out = egui::vec2(turn.sin(), -turn.cos());
                let side = egui::vec2(-out.y, out.x) * 5.0;
                let tail = pos - out * 11.0;
                painter.add(egui::Shape::convex_polygon(
                    vec![pos, tail + side, tail - side],
                    color,
                    egui::Stroke::new(1.0_f32, palette.map.ocean),
                ));
            }
            Self::Correspondent => {
                painter.circle_stroke(pos, 5.0, egui::Stroke::new(2.0_f32, color));
            }
        }
    }

    const fn label(self) -> Key {
        match self {
            Self::Antenna => key::MAP_ANTENNA,
            Self::Correspondent => key::MAP_TO_DX,
        }
    }

    #[must_use]
    pub fn text(self, bearing: f32, lang: Language) -> String {
        let bearing = format!("{bearing:.0}");
        Msg::new(self.label()).arg("bearing", bearing).text(lang)
    }
}

/// Znaki kierunków na obwodzie mapy azymutalnej i ich podpisy w rogu każdej mapy.
pub fn draw_pointers(
    painter: &egui::Painter,
    view: &MapView,
    canvas: egui::Rect,
    palette: &Palette,
    pointers: &[(Pointer, f32)],
    lang: Language,
) {
    if let MapProjection::Azimuthal(_) = view.projection {
        for (pointer, bearing) in pointers {
            let turn = f64::from(*bearing).to_radians();
            let pos = view.place([turn.sin() * 0.5, -turn.cos() * 0.5]);
            pointer.draw(painter, pos, *bearing, palette);
        }
    }
    let mut corner = canvas.right_bottom() - egui::vec2(8.0, 6.0);
    for (pointer, bearing) in pointers.iter().rev() {
        let font = egui::FontId::proportional(11.0);
        let text = pointer.text(*bearing, lang);
        let galley = painter.layout_no_wrap(text, font, palette.map.compass_text);
        let rect = egui::Align2::RIGHT_BOTTOM.anchor_size(corner, galley.size());
        let back = egui::Rect::from_min_max(rect.min - egui::vec2(18.0, 1.0), rect.max);
        painter.rect_filled(back.expand(2.0), 3.0, palette.map.ocean.alpha(205));
        painter.galley(rect.min, galley, palette.map.compass_text);
        let mark = egui::pos2(rect.left() - 9.0, rect.center().y);
        // W legendzie trójkąt zawsze wskazuje w górę.
        let mark = mark
            + match pointer {
                Pointer::Antenna => egui::vec2(0.0, -5.5),
                Pointer::Correspondent => egui::Vec2::ZERO,
            };
        pointer.draw(painter, mark, 0.0, palette);
        corner.y = back.top() - 5.0;
    }
}
