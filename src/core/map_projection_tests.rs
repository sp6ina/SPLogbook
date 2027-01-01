// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn at(latitude: f64, longitude: f64) -> Coordinates {
    Coordinates::new(latitude, longitude)
}

/// Stacje, od których liczone są kryteria: Polska, półkula południowa, równik, bieguny i ±180°.
const STATIONS: [(f64, f64); 11] = [
    (51.1, 17.0),
    (-41.3, 174.8),
    (0.0, 0.0),
    (0.0, -78.5),
    (90.0, 0.0),
    (-90.0, 0.0),
    (89.98, 25.0),
    (65.0, 180.0),
    (-16.5, -180.0),
    (-54.8, -68.3),
    (52.0, -179.9),
];

fn everywhere() -> Vec<Coordinates> {
    let mut points = Vec::new();
    for lat in (-90..=90).step_by(9) {
        for lon in (-180..=180).step_by(12) {
            points.push(at(f64::from(lat), f64::from(lon)));
            points.push(at(f64::from(lat) * 0.987, f64::from(lon) * 0.991));
        }
    }
    points
}

fn turn_deg(a: f64, b: f64) -> f64 {
    let turn = (a - b).rem_euclid(360.0);
    turn.min(360.0 - turn)
}

/// Kryterium 5 Bramki `#3`: kierunek i odległość na mapie są takie jak w całym programie.
#[test]
fn v160_3b_azimuthal_map_agrees_with_bearing_and_distance() {
    let mut compared = 0;
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        let map = Azimuthal::new(station);
        for point in everywhere() {
            let [x, y] = map.forward(point);
            assert!(x.is_finite() && y.is_finite(), "{station:?} {point:?}");
            let km = calculate_distance_km(station, point);
            assert!(
                (x.hypot(y) - km).abs() < 0.002,
                "{station:?} {point:?}: {km} km"
            );
            // W środku i na antypodach kierunek nie istnieje.
            if !(1.0..HALF_CIRCUMFERENCE_KM - 1.0).contains(&km) {
                continue;
            }
            let bearing = calculate_bearing_deg(station, point);
            let shown = x.atan2(y).to_degrees();
            assert!(
                turn_deg(shown, bearing) < 1e-6,
                "{station:?} {point:?}: {bearing}°"
            );
            compared += 1;
        }
    }
    assert!(compared > 10_000, "{compared}");
}

#[test]
fn v160_3b_azimuthal_map_works_in_both_directions() {
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        let map = Azimuthal::new(station);
        for point in everywhere() {
            let back = map.inverse(map.forward(point)).expect("on the map");
            assert!((-90.0..=90.0).contains(&back.latitude), "{back:?}");
            assert!((-180.0..=180.0).contains(&back.longitude), "{back:?}");
            let miss = calculate_distance_km(point, back);
            assert!(miss < 0.002, "{station:?} {point:?}: {back:?}, {miss} km");
        }
    }
}

#[test]
fn v160_3b_the_centre_and_the_antipode_are_defined() {
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        let map = Azimuthal::new(station);
        let centre = map.forward(station);
        assert!(centre[0].hypot(centre[1]) < 1e-6, "{station:?}: {centre:?}");
        assert_eq!(map.inverse([0.0, 0.0]), Some(station));
        let antipode = at(-lat, wrap_lon(lon + 180.0));
        let [x, y] = map.forward(antipode);
        assert!(
            (x.hypot(y) - HALF_CIRCUMFERENCE_KM).abs() < 0.001,
            "{station:?}"
        );
        let edge = map.inverse([0.0, HALF_CIRCUMFERENCE_KM]).expect("the edge");
        assert!(calculate_distance_km(edge, antipode) < 0.002, "{edge:?}");
        assert_eq!(map.inverse([0.0, HALF_CIRCUMFERENCE_KM + 1.0]), None);
        assert_eq!(map.inverse([f64::NAN, 0.0]), None);
    }
}

#[test]
fn v160_3b_both_maps_return_the_point_they_show() {
    let point = at(-33.9, 151.2);
    for map in [
        MapProjection::World,
        MapProjection::Azimuthal(Azimuthal::new(at(51.1, 17.0))),
    ] {
        let plane = map.plane(point);
        assert!(plane[0].abs() <= 0.5 && plane[1].abs() <= 0.5);
        let back = map.point_at(plane).expect("on the map");
        assert!(calculate_distance_km(point, back) < 0.002, "{map:?}");
        assert_eq!(map.point_at([0.51, 0.0]), None);
        assert_eq!(map.point_at([0.0, -0.51]), None);
    }
    // Róg kwadratu leży poza tarczą.
    let azimuthal = MapProjection::Azimuthal(Azimuthal::new(point));
    assert_eq!(azimuthal.point_at([0.4, 0.4]), None);
}

#[test]
fn v160_3b_short_and_long_path_meet_at_the_same_station() {
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        for dx in [at(35.7, 139.7), at(-33.9, 18.4), at(21.3, -157.9)] {
            let route = Route::between(station, dx);
            assert!((route.short_km + route.long_km - 40_030.0).abs() < 1.0);
            assert!((turn_deg(route.short_deg, route.long_deg) - 180.0).abs() < 1e-9);
            for (bearing, km) in [
                (route.short_deg, route.short_km),
                (route.long_deg, route.long_km),
            ] {
                let points = path(station, bearing, km);
                assert!(calculate_distance_km(points[0], station) < 0.01);
                let end = points[points.len() - 1];
                assert!(
                    calculate_distance_km(end, dx) < 0.01,
                    "{station:?}: {end:?}"
                );
                let length: f64 = (points.windows(2))
                    .map(|pair| calculate_distance_km(pair[0], pair[1]))
                    .sum();
                assert!((length - km).abs() < 0.1, "{length} km, expected {km}");
            }
        }
    }
}

/// Wiązka ma na brzegach właściwy kierunek i zasięg niezależnie od tego, gdzie jest stacja.
#[test]
fn v160_3b_the_beam_has_true_bearings_and_reach() {
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        for (bearing, width) in [(0.0, 50.0), (90.0, 30.0), (355.0, 60.0), (200.0, 5.0)] {
            let beam = sector(station, bearing, width, 5000.0);
            let mut widest: f64 = 0.0;
            for (point, _) in &beam.vertices[1..] {
                let km = calculate_distance_km(station, *point);
                assert!((600.0..5000.1).contains(&km), "{km}");
                let off = turn_deg(calculate_bearing_deg(station, *point), bearing);
                assert!(off <= width / 2.0 + 1e-6, "{station:?}: {off}°");
                widest = widest.max(off);
            }
            assert!((widest - width / 2.0).abs() < 1e-6, "{widest}");
            let outline = sector_outline(station, bearing, width, 5000.0);
            let far = |km: &f64| (km - 5000.0).abs() < 0.1;
            let kms = outline.iter().map(|p| calculate_distance_km(station, *p));
            assert!(kms.filter(far).count() >= 3);
        }
    }
}

/// Żaden odcinek nie przeskakuje przez mapę, a cięcie na ±180° dochodzi do obu krawędzi.
#[test]
fn v160_3b_lines_are_cut_at_the_edge_of_the_map() {
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        let azimuthal = MapProjection::Azimuthal(Azimuthal::new(station));
        for map in [MapProjection::World, azimuthal] {
            for bearing in (0..360).step_by(15) {
                let points = path(station, f64::from(bearing), 39_000.0);
                for line in map.trace(&points) {
                    for pair in line.windows(2) {
                        let [x, y] = [pair[1][0] - pair[0][0], pair[1][1] - pair[0][1]];
                        assert!(x.hypot(y) < 0.1, "{map:?} {bearing}°: {pair:?}");
                        assert!(pair[1][0].abs() <= 0.5 + 1e-9, "{pair:?}");
                    }
                }
            }
        }
    }
    let across = MapProjection::World.trace(&[at(10.0, 170.0), at(20.0, -170.0)]);
    assert_eq!(across.len(), 2);
    let (east, west) = (across[0][across[0].len() - 1], across[1][0]);
    assert!((east[0] - 0.5).abs() < 1e-9 && (west[0] + 0.5).abs() < 1e-9);
    assert!((east[1] - west[1]).abs() < 1e-9);
}

/// Na mapie azymutalnej droga krótka i długa są prostymi przez środek.
#[test]
fn v160_3b_routes_from_the_centre_are_straight_lines() {
    let station = at(51.1, 17.0);
    let map = MapProjection::Azimuthal(Azimuthal::new(station));
    let route = Route::between(station, at(-33.9, 151.2));
    let (sin, cos) = route.short_deg.to_radians().sin_cos();
    for (bearing, km) in [
        (route.short_deg, route.short_km),
        (route.long_deg, route.long_km),
    ] {
        for [x, y] in map.trace(&path(station, bearing, km)).concat() {
            assert!((x * -cos - y * sin).abs() < 1e-6, "{x} {y}");
        }
    }
    // Długa biegnie w przeciwną stronę do krawędzi, a kończy się przy korespondencie.
    let long = map.trace(&path(station, route.long_deg, route.long_km));
    assert_eq!(long.len(), 2, "{long:?}");
}

fn covers(mesh: &PlaneMesh, [x, y]: [f64; 2]) -> usize {
    let side = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    (mesh.indices.as_chunks::<3>().0.iter())
        .filter(|triangle| {
            let [a, b, c] = triangle.map(|i| mesh.positions[i as usize]);
            let sides = [side(a, b), side(b, c), side(c, a)];
            sides.iter().all(|s| *s > 0.0) || sides.iter().all(|s| *s < 0.0)
        })
        .count()
}

/// Kwadrat 20° × 20° dookoła antypodów, bieguna, ±180° albo środka zajmuje dokładnie swoje
/// miejsce: nie zalewa tarczy i nie znika.
#[test]
fn v160_3b_an_area_around_the_antipode_neither_floods_nor_vanishes() {
    let square = |south: f64, west: f64| SurfaceMesh {
        vertices: vec![
            (at(south, west), 0.0),
            (at(south, west + 20.0), 0.0),
            (at(south + 20.0, west + 20.0), 1.0),
            (at(south + 20.0, west), 1.0),
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    for (lat, lon) in STATIONS {
        let station = at(lat, lon);
        let map = MapProjection::Azimuthal(Azimuthal::new(station));
        let antipode = at(-lat, wrap_lon(lon + 180.0));
        let around = |centre: Coordinates| {
            let south = (centre.latitude - 7.0).clamp(-90.0, 70.0);
            (south, (centre.longitude - 9.0).clamp(-180.0, 160.0))
        };
        for (south, west) in [around(antipode), around(station), (30.0, 40.0)] {
            let mesh = map.mesh(&square(south, west), Edges::Chart);
            assert!(mesh.indices.len() < 90_000, "{}", mesh.indices.len());
            assert!(mesh.positions.iter().all(|p| p[0].hypot(p[1]) < 0.500_001));
            let mut inside = 0;
            for (n, point) in everywhere().into_iter().enumerate() {
                let (up, right) = (point.latitude - south, point.longitude - west);
                let edge = |v: f64| v.abs() < 0.5 || (v - 20.0).abs() < 0.5;
                let near = calculate_distance_km(point, antipode) < 60.0
                    || point.latitude.abs() > 89.9
                    || point.longitude.abs() > 179.9;
                let expected = (0.0..20.0).contains(&up) && (0.0..20.0).contains(&right);
                let skipped = !expected && n % 7 != 0;
                if skipped || near || edge(up) || edge(right) {
                    continue;
                }
                inside += usize::from(expected);
                assert_eq!(
                    covers(&mesh, map.plane(point)),
                    usize::from(expected),
                    "{station:?}: {point:?} of {south} {west}"
                );
            }
            assert!(inside > 0, "{station:?} {south} {west}");
        }
    }
}

/// Wiązka przez ±180° jest przy obu krawędziach mapy prostokątnej, a nie w poprzek niej.
#[test]
fn v160_3b_a_beam_across_the_date_line_shows_at_both_edges() {
    for (lat, lon, bearing) in [
        (-41.3, 174.8, 90.0),
        (65.0, -178.0, 270.0),
        (70.0, 20.0, 5.0),
    ] {
        let station = at(lat, lon);
        let mesh =
            MapProjection::World.mesh(&sector(station, bearing, 40.0, 5000.0), Edges::Sphere);
        for point in everywhere() {
            let km = calculate_distance_km(station, point);
            let off = turn_deg(calculate_bearing_deg(station, point), bearing);
            let close = (km - 5000.0).abs() < 60.0 || km < 100.0 || (off - 20.0).abs() < 1.0;
            if close || point.latitude.abs() > 89.0 || point.longitude.abs() > 179.9 {
                continue;
            }
            let expected = usize::from(km < 5000.0 && off < 20.0);
            let shown = covers(&mesh, MapProjection::World.plane(point));
            assert_eq!(
                shown, expected,
                "{station:?}: {point:?}, {km:.0} km, {off:.0}°"
            );
        }
    }
}

/// `G-10-LOW-03`: punkt bez położenia (z uszkodzonego pliku) nie dzieli krawędzi bez końca.
#[test]
fn v160_7c_a_point_without_a_position_ends_the_line() {
    let home = at(51.0, 17.0);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for point in [at(bad, 17.0), at(51.0, bad)] {
            for map in [
                MapProjection::World,
                MapProjection::Azimuthal(Azimuthal::new(home)),
            ] {
                let lines = map.trace(&[home, point, home]);
                assert!(lines.len() <= 3, "{bad}: {} lines", lines.len());
            }
        }
    }
}
