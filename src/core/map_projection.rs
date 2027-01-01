// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Projekcje mapy świata oraz trasy i wiązki po powierzchni Ziemi.
//!
//! Projekcja azymutalna równoodległościowa: J. P. Snyder, „Map Projections — A Working
//! Manual”, USGS Professional Paper 1395, s. 191–202 (wzory dla kuli). Od środka mapy
//! zachowuje kierunek i odległość, więc zgadza się z [`calculate_bearing_deg`] i
//! [`calculate_distance_km`].

use crate::core::geo::{
    Coordinates, EARTH_RADIUS_KM, calculate_bearing_deg, calculate_distance_km,
    calculate_long_path_deg,
};
use std::collections::HashMap;
use std::f64::consts::PI;

/// Połowa obwodu Ziemi: odległość do antypodów i promień mapy azymutalnej.
pub const HALF_CIRCUMFERENCE_KM: f64 = PI * EARTH_RADIUS_KM;

/// Dopuszczalne odejście prostego odcinka od prawdziwej linii, w szerokościach mapy.
const TOLERANCE: f64 = 0.0008;
/// Dłuższy odcinek zawsze jest dzielony: linia w kształcie litery S ma środek na cięciwie.
const LONGEST_DEG: f64 = 15.0;
/// Krótszy odcinek nie jest już dzielony; zostaje przerwany (antypody albo biegun).
const SHORTEST_DEG: f64 = 0.03;

/// Projekcja azymutalna równoodległościowa ze środkiem w `center`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Azimuthal {
    center: Coordinates,
    sin_lat: f64,
    cos_lat: f64,
}

impl Azimuthal {
    #[must_use]
    pub fn new(center: Coordinates) -> Self {
        let (sin_lat, cos_lat) = center.latitude.to_radians().sin_cos();
        Self {
            center,
            sin_lat,
            cos_lat,
        }
    }

    #[must_use]
    pub const fn center(&self) -> Coordinates {
        self.center
    }

    /// Punkt na płaszczyźnie w kilometrach: `x` na wschód, `y` na północ. Środek leży
    /// w `(0, 0)`, a antypody, które nie mają kierunku, na północnej krawędzi.
    #[must_use]
    pub fn forward(&self, point: Coordinates) -> [f64; 2] {
        let (sin_lat, cos_lat) = point.latitude.to_radians().sin_cos();
        let (sin_lon, cos_lon) = (point.longitude - self.center.longitude)
            .to_radians()
            .sin_cos();
        let east = cos_lat * sin_lon;
        let north = self.cos_lat * sin_lat - self.sin_lat * cos_lat * cos_lon;
        let cos_c = self.sin_lat * sin_lat + self.cos_lat * cos_lat * cos_lon;
        let sin_c = east.hypot(north);
        if sin_c == 0.0 {
            let edge = if cos_c < 0.0 {
                HALF_CIRCUMFERENCE_KM
            } else {
                0.0
            };
            return [0.0, edge];
        }
        let km = EARTH_RADIUS_KM * sin_c.atan2(cos_c);
        [km * east / sin_c, km * north / sin_c]
    }

    /// Odwrotność [`Self::forward`]; `None` poza tarczą, czyli dalej niż antypody.
    #[must_use]
    pub fn inverse(&self, [x, y]: [f64; 2]) -> Option<Coordinates> {
        let km = x.hypot(y);
        if km.is_nan() || km > HALF_CIRCUMFERENCE_KM * (1.0 + 1e-12) {
            return None;
        }
        if km == 0.0 {
            return Some(self.center);
        }
        let (sin_c, cos_c) = (km / EARTH_RADIUS_KM).sin_cos();
        let (east, north) = (x / km, y / km);
        let sin_lat = cos_c * self.sin_lat + north * sin_c * self.cos_lat;
        let lon = (east * sin_c).atan2(self.cos_lat * cos_c - north * self.sin_lat * sin_c);
        Some(Coordinates::new(
            sin_lat.clamp(-1.0, 1.0).asin().to_degrees(),
            wrap_lon(self.center.longitude + lon.to_degrees()),
        ))
    }

    /// Cała tarcza jako siatka z wartością w każdym punkcie; trójkąty z samymi zerami odpadają.
    /// Oczka co 2° odległości i 3° kierunku leżą wprost na mapie, więc nic nie trzeba dzielić,
    /// a wielkość siatki nie zależy od miejsca antypodów i biegunów.
    #[must_use]
    pub fn disc(&self, value: impl Fn(Coordinates) -> f32) -> PlaneMesh {
        const RINGS: u32 = 90;
        const COLUMNS: u32 = 120;
        let mut mesh = PlaneMesh {
            positions: vec![[0.0, 0.0]],
            values: vec![value(self.center)],
            indices: Vec::new(),
        };
        for ring in 1..=RINGS {
            let part = f64::from(ring) / f64::from(RINGS);
            for column in 0..COLUMNS {
                let bearing = f64::from(column) / f64::from(COLUMNS) * 360.0;
                let (east, north) = bearing.to_radians().sin_cos();
                let at = destination(self.center, bearing, HALF_CIRCUMFERENCE_KM * part);
                mesh.positions
                    .push([east * part / 2.0, -north * part / 2.0]);
                mesh.values.push(value(at));
            }
        }
        let at = |ring: u32, column: u32| 1 + (ring - 1) * COLUMNS + column % COLUMNS;
        let mut push = |triangle: [u32; 3]| {
            if triangle.iter().any(|&i| mesh.values[i as usize] > 0.0) {
                mesh.indices.extend(triangle);
            }
        };
        for column in 0..COLUMNS {
            push([0, at(1, column), at(1, column + 1)]);
            for ring in 1..RINGS {
                let (a, b) = (at(ring, column), at(ring, column + 1));
                let (c, d) = (at(ring + 1, column), at(ring + 1, column + 1));
                push([a, c, b]);
                push([b, c, d]);
            }
        }
        mesh
    }
}

/// Długość geograficzna sprowadzona do `-180..=180`.
#[must_use]
pub fn wrap_lon(lon: f64) -> f64 {
    if (-180.0..=180.0).contains(&lon) {
        lon
    } else {
        (lon + 180.0).rem_euclid(360.0) - 180.0
    }
}

/// Punkt odległy o `km` od `from` w kierunku `bearing_deg`, także za antypodami.
#[must_use]
pub fn destination(from: Coordinates, bearing_deg: f64, km: f64) -> Coordinates {
    let around = km.rem_euclid(2.0 * HALF_CIRCUMFERENCE_KM);
    let (bearing, km) = if around > HALF_CIRCUMFERENCE_KM {
        (bearing_deg + 180.0, 2.0 * HALF_CIRCUMFERENCE_KM - around)
    } else {
        (bearing_deg, around)
    };
    let (east, north) = bearing.to_radians().sin_cos();
    Azimuthal::new(from)
        .inverse([km * east, km * north])
        .unwrap_or(from)
}

/// Punkty drogi po powierzchni Ziemi: `km` od `from` w kierunku `bearing_deg`.
#[must_use]
pub fn path(from: Coordinates, bearing_deg: f64, km: f64) -> Vec<Coordinates> {
    let steps = (km / 250.0).ceil().clamp(2.0, 200.0) as u32;
    (0..=steps)
        .map(|i| destination(from, bearing_deg, km * f64::from(i) / f64::from(steps)))
        .collect()
}

/// Droga krótka i długa między dwiema stacjami.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Route {
    pub short_deg: f64,
    pub short_km: f64,
    pub long_deg: f64,
    pub long_km: f64,
}

impl Route {
    #[must_use]
    pub fn between(from: Coordinates, to: Coordinates) -> Self {
        let short_deg = calculate_bearing_deg(from, to);
        let short_km = calculate_distance_km(from, to);
        Self {
            short_deg,
            short_km,
            long_deg: calculate_long_path_deg(short_deg),
            long_km: 2.0 * HALF_CIRCUMFERENCE_KM - short_km,
        }
    }
}

/// Siatka na powierzchni Ziemi: wierzchołki z wartością (np. siłą cienia) i trójkąty.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SurfaceMesh {
    pub vertices: Vec<(Coordinates, f32)>,
    pub triangles: Vec<[u32; 3]>,
}

/// Wycinek koła o środku w `from`: wiązka anteny szerokości `width_deg` i zasięgu `km`.
#[must_use]
pub fn sector(from: Coordinates, bearing_deg: f64, width_deg: f64, km: f64) -> SurfaceMesh {
    const RINGS: u32 = 8;
    let columns = (width_deg / 5.0).ceil().clamp(2.0, 72.0) as u32;
    let mut mesh = SurfaceMesh::default();
    mesh.vertices.push((from, 1.0));
    for ring in 1..=RINGS {
        for column in 0..=columns {
            let part = f64::from(column) / f64::from(columns) - 0.5;
            let bearing = bearing_deg + width_deg * part;
            let km = km * f64::from(ring) / f64::from(RINGS);
            mesh.vertices.push((destination(from, bearing, km), 1.0));
        }
    }
    let at = |ring: u32, column: u32| 1 + (ring - 1) * (columns + 1) + column;
    for column in 0..columns {
        mesh.triangles.push([0, at(1, column), at(1, column + 1)]);
        for ring in 1..RINGS {
            let (a, b) = (at(ring, column), at(ring, column + 1));
            let (c, d) = (at(ring + 1, column), at(ring + 1, column + 1));
            mesh.triangles.extend([[a, c, b], [b, c, d]]);
        }
    }
    mesh
}

/// Brzeg wycinka z [`sector`]: od środka po jednym ramieniu, łukiem i z powrotem.
#[must_use]
pub fn sector_outline(
    from: Coordinates,
    bearing_deg: f64,
    width_deg: f64,
    km: f64,
) -> Vec<Coordinates> {
    let half = width_deg / 2.0;
    let mut outline = path(from, bearing_deg - half, km);
    let steps = (width_deg / 5.0).ceil().clamp(2.0, 72.0) as u32;
    outline.extend((1..steps).map(|i| {
        let part = f64::from(i) / f64::from(steps);
        destination(from, bearing_deg - half + width_deg * part, km)
    }));
    outline.extend(path(from, bearing_deg + half, km).into_iter().rev());
    outline
}

/// Czym jest krawędź trójkąta między wierzchołkami.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edges {
    /// Odcinkiem na siatce długości i szerokości (kontury lądów, cień nocy).
    Chart,
    /// Łukiem koła wielkiego (wiązka anteny).
    Sphere,
}

impl Edges {
    fn middle(self, a: Coordinates, b: Coordinates) -> Coordinates {
        match self {
            Self::Chart => Coordinates::new(
                f64::midpoint(a.latitude, b.latitude),
                f64::midpoint(a.longitude, b.longitude),
            ),
            Self::Sphere => middle_of_arc(a, b),
        }
    }

    /// Długość krawędzi w stopniach.
    fn length(self, a: Coordinates, b: Coordinates) -> f64 {
        match self {
            Self::Chart => (a.latitude - b.latitude).hypot(a.longitude - b.longitude),
            Self::Sphere => (calculate_distance_km(a, b) / EARTH_RADIUS_KM).to_degrees(),
        }
    }
}

/// Siatka po projekcji: położenia jak w [`MapProjection::plane`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaneMesh {
    pub positions: Vec<[f64; 2]>,
    pub values: Vec<f32>,
    pub indices: Vec<u32>,
}

/// Widok mapy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MapProjection {
    /// Prostokątna: długość i szerokość wprost na osiach.
    World,
    Azimuthal(Azimuthal),
}

impl MapProjection {
    /// Stosunek szerokości mapy do wysokości.
    #[must_use]
    pub const fn aspect(&self) -> f32 {
        match self {
            Self::World => 2.0,
            Self::Azimuthal(_) => 1.0,
        }
    }

    /// Położenie na mapie w ułamku jej szerokości i wysokości: `-0.5..=0.5`, `y` w dół.
    #[must_use]
    pub fn plane(&self, point: Coordinates) -> [f64; 2] {
        match self {
            Self::World => [point.longitude / 360.0, -point.latitude / 180.0],
            Self::Azimuthal(azimuthal) => {
                let [x, y] = azimuthal.forward(point);
                let size = 2.0 * HALF_CIRCUMFERENCE_KM;
                [x / size, -y / size]
            }
        }
    }

    /// Punkt Ziemi pod położeniem na mapie; `None` poza mapą.
    #[must_use]
    pub fn point_at(&self, [x, y]: [f64; 2]) -> Option<Coordinates> {
        match self {
            Self::World => {
                (x.abs() <= 0.5 && y.abs() <= 0.5).then(|| Coordinates::new(-y * 180.0, x * 360.0))
            }
            Self::Azimuthal(azimuthal) => {
                let size = 2.0 * HALF_CIRCUMFERENCE_KM;
                azimuthal.inverse([x * size, -y * size])
            }
        }
    }

    /// Linia przez `points` (łuki kół wielkich) jako łamane na mapie. Tam, gdzie mapa jest
    /// rozcięta (±180°, antypody), linia kończy się na krawędzi i zaczyna po drugiej stronie.
    #[must_use]
    pub fn trace(&self, points: &[Coordinates]) -> Vec<Vec<[f64; 2]>> {
        let mut lines = vec![Vec::new()];
        if let Some(&first) = points.first() {
            lines[0].push(self.plane(first));
        }
        for pair in points.windows(2) {
            self.trace_step(pair[0], pair[1], &mut lines);
        }
        lines.retain(|line| line.len() > 1);
        lines
    }

    fn trace_step(&self, from: Coordinates, to: Coordinates, lines: &mut Vec<Vec<[f64; 2]>>) {
        match self.edge(from, to, Edges::Sphere) {
            Edge::Split(middle) => {
                self.trace_step(from, middle, lines);
                self.trace_step(middle, to, lines);
            }
            Edge::Broken => lines.push(vec![self.plane(to)]),
            Edge::Straight => {
                let end = self.plane(to);
                let start = lines.last().and_then(|line| line.last()).copied();
                let start = start.unwrap_or(end);
                let [x, y] = self.step(start, end);
                let mut end = [start[0] + x, start[1] + y];
                if matches!(self, Self::World) && end[0].abs() > 0.5 + 1e-9 {
                    // Przejście przez ±180°.
                    let side = 0.5_f64.copysign(x);
                    let y = start[1] + y * ((side - start[0]) / x).clamp(0.0, 1.0);
                    if let Some(line) = lines.last_mut() {
                        line.push([side, y]);
                    }
                    lines.push(vec![[-side, y]]);
                    end[0] -= 2.0 * side;
                }
                if let Some(line) = lines.last_mut() {
                    line.push(end);
                }
            }
        }
    }

    /// Przesunięcie na mapie od `from` do `to` krótszą drogą, także przez ±180°.
    fn step(&self, from: [f64; 2], to: [f64; 2]) -> [f64; 2] {
        let mut x = to[0] - from[0];
        if matches!(self, Self::World) {
            x -= x.round();
        }
        [x, to[1] - from[1]]
    }

    /// Czy odcinek na mapie wystarczy w miejsce krawędzi, czy trzeba ją podzielić.
    fn edge(&self, a: Coordinates, b: Coordinates, edges: Edges) -> Edge {
        // Punkt bez położenia: podziałów takiej krawędzi byłoby bez końca (`G-10-LOW-03`).
        if ![a, b]
            .iter()
            .flat_map(|at| self.plane(*at))
            .all(f64::is_finite)
        {
            return Edge::Broken;
        }
        let middle = edges.middle(a, b);
        if edges.length(a, b) > LONGEST_DEG {
            return Edge::Split(middle);
        }
        let start = self.plane(a);
        let [x, y] = self.step(start, self.plane(b));
        let [mx, my] = self.step(start, self.plane(middle));
        if (mx - x / 2.0).hypot(my - y / 2.0) <= TOLERANCE {
            Edge::Straight
        } else if Edges::Sphere.length(a, b) < SHORTEST_DEG {
            Edge::Broken
        } else {
            Edge::Split(middle)
        }
    }

    /// Siatka na mapie. Trójkąty są dzielone tak, by krawędzie zgadzały się z projekcją, a te,
    /// przez które mapa jest rozcięta (okolica antypodów i biegunów, poniżej 0,2°), odpadają,
    /// więc ląd zawierający antypody nie zalewa całej tarczy.
    #[must_use]
    pub fn mesh(&self, surface: &SurfaceMesh, edges: Edges) -> PlaneMesh {
        if matches!((self, edges), (Self::World, Edges::Chart)) {
            return PlaneMesh {
                positions: (surface.vertices.iter())
                    .map(|(point, _)| self.plane(*point))
                    .collect(),
                values: surface.vertices.iter().map(|(_, value)| *value).collect(),
                indices: surface.triangles.iter().flatten().copied().collect(),
            };
        }
        let mut vertices = surface.vertices.clone();
        let mut known: HashMap<(u32, u32), Side> = HashMap::new();
        let mut waiting = surface.triangles.clone();
        let mut triangles = Vec::with_capacity(waiting.len());
        while !waiting.is_empty() {
            while let Some(triangle) = waiting.pop() {
                match self.divide(triangle, edges, &mut vertices, &mut known) {
                    Divided::Whole => triangles.push(triangle),
                    Divided::Lost => {}
                    Divided::Parts(parts) => waiting.extend(parts),
                }
            }
            // Krawędź gotowego trójkąta mogła zostać podzielona u sąsiada.
            let split =
                |a: u32, b: u32| matches!(known.get(&(a.min(b), a.max(b))), Some(Side::Split(_)));
            triangles.retain(|&triangle| {
                let [a, b, c] = triangle;
                let whole = !(split(a, b) || split(b, c) || split(c, a));
                if !whole {
                    waiting.push(triangle);
                }
                whole
            });
        }
        let mut mesh = PlaneMesh {
            positions: vertices.iter().map(|(at, _)| self.plane(*at)).collect(),
            values: vertices.iter().map(|(_, value)| *value).collect(),
            indices: Vec::with_capacity(triangles.len() * 3),
        };
        for triangle in triangles {
            self.push_triangle(&mut mesh, triangle);
        }
        mesh
    }

    /// Podział trójkąta. Najdłuższa krawędź dzieli się zawsze, gdy dzieli się którakolwiek:
    /// bez tego podział spłaszczonego trójkąta wracałby w kółko do tego samego.
    fn divide(
        &self,
        triangle: [u32; 3],
        edges: Edges,
        vertices: &mut Vec<(Coordinates, f32)>,
        known: &mut HashMap<(u32, u32), Side>,
    ) -> Divided {
        let corners = |i: usize| (triangle[i], triangle[(i + 1) % 3]);
        let mut sides = [0, 1, 2].map(|i| {
            let (a, b) = corners(i);
            *known.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let ((from, low), (to, high)) = (vertices[a as usize], vertices[b as usize]);
                match self.edge(from, to, edges) {
                    Edge::Straight => Side::Straight,
                    Edge::Broken => Side::Broken,
                    Edge::Split(middle) => {
                        vertices.push((middle, f32::midpoint(low, high)));
                        Side::Split(vertices.len() as u32 - 1)
                    }
                }
            })
        });
        let is_split = |side: &Side| matches!(side, Side::Split(_));
        if sides.iter().any(is_split) {
            let length = |i: usize| {
                let (a, b) = corners(i);
                edges.length(vertices[a as usize].0, vertices[b as usize].0)
            };
            let lengths = [length(0), length(1), length(2)];
            let longest = (0..3).fold(
                0,
                |best, i| if lengths[i] > lengths[best] { i } else { best },
            );
            if !is_split(&sides[longest]) {
                let (a, b) = corners(longest);
                let ((from, low), (to, high)) = (vertices[a as usize], vertices[b as usize]);
                vertices.push((edges.middle(from, to), f32::midpoint(low, high)));
                sides[longest] = Side::Split(vertices.len() as u32 - 1);
                known.insert((a.min(b), a.max(b)), sides[longest]);
            }
        }
        split_triangle(triangle, sides)
    }

    /// Trójkąt przez ±180° jest rysowany przy obu krawędziach; rysujący przycina go do mapy.
    fn push_triangle(&self, mesh: &mut PlaneMesh, triangle: [u32; 3]) {
        let [a, b, c] = triangle.map(|i| mesh.positions[i as usize]);
        let whole = [a, b, c];
        let mut moved = whole;
        for corner in &mut moved[1..] {
            let [x, y] = self.step(a, *corner);
            *corner = [a[0] + x, a[1] + y];
        }
        if moved
            .iter()
            .zip(whole)
            .all(|(m, w)| (m[0] - w[0]).abs() < 0.5)
        {
            mesh.indices.extend(triangle);
            return;
        }
        let beyond = moved.iter().any(|corner| corner[0] > 0.5);
        for shift in [0.0, if beyond { -1.0 } else { 1.0 }] {
            for (corner, index) in moved.iter().zip(triangle) {
                mesh.indices.push(mesh.positions.len() as u32);
                mesh.positions.push([corner[0] + shift, corner[1]]);
                mesh.values.push(mesh.values[index as usize]);
            }
        }
    }
}

enum Edge {
    Straight,
    Split(Coordinates),
    Broken,
}

#[derive(Clone, Copy)]
enum Side {
    Straight,
    /// Numer wierzchołka w połowie krawędzi.
    Split(u32),
    Broken,
}

enum Divided {
    Whole,
    Parts(Vec<[u32; 3]>),
    Lost,
}

/// Podział trójkąta według podzielonych krawędzi. Sąsiad dzieli wspólną krawędź tak samo, więc
/// między trójkątami nie ma szczelin.
fn split_triangle([a, b, c]: [u32; 3], sides: [Side; 3]) -> Divided {
    let middle = |side: Side| match side {
        Side::Split(vertex) => Some(vertex),
        Side::Straight | Side::Broken => None,
    };
    let parts = match sides.map(middle) {
        [None, None, None] => {
            return if sides.iter().any(|side| matches!(side, Side::Broken)) {
                Divided::Lost
            } else {
                Divided::Whole
            };
        }
        [Some(ab), Some(bc), Some(ca)] => {
            vec![[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
        }
        [Some(ab), None, None] => vec![[a, ab, c], [ab, b, c]],
        [None, Some(bc), None] => vec![[a, b, bc], [a, bc, c]],
        [None, None, Some(ca)] => vec![[a, b, ca], [ca, b, c]],
        [Some(ab), Some(bc), None] => vec![[a, ab, c], [ab, bc, c], [ab, b, bc]],
        [None, Some(bc), Some(ca)] => vec![[a, b, bc], [a, bc, ca], [ca, bc, c]],
        [Some(ab), None, Some(ca)] => vec![[a, ab, ca], [ab, b, ca], [ca, b, c]],
    };
    Divided::Parts(parts)
}

fn unit_vector(point: Coordinates) -> [f64; 3] {
    let (sin_lat, cos_lat) = point.latitude.to_radians().sin_cos();
    let (sin_lon, cos_lon) = point.longitude.to_radians().sin_cos();
    [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
}

pub(super) fn middle_of_arc(a: Coordinates, b: Coordinates) -> Coordinates {
    let (a, b) = (unit_vector(a), unit_vector(b));
    let [x, y, z] = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let latitude = z.atan2(x.hypot(y)).to_degrees();
    Coordinates::new(latitude, y.atan2(x).to_degrees())
}

#[cfg(test)]
#[path = "map_projection_tests.rs"]
mod tests;
