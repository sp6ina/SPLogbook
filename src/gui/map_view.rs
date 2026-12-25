// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mapa na ekranie: projekcja z [`crate::core::map_projection`] dopasowana do prostokąta mapy,
//! przybliżona i przesunięta. Każda warstwa mapy rysuje przez ten sam widok.

use crate::core::geo::Coordinates;
use crate::core::map_projection::{MapProjection, PlaneMesh};
use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapView {
    pub projection: MapProjection,
    /// Prostokąt całej mapy przy przybliżeniu 1.
    pub rect: egui::Rect,
    pub zoom: f32,
    /// Przesunięcie w punktach ekranu.
    pub pan: egui::Vec2,
}

impl MapView {
    /// Miejsce na ekranie dla położenia z [`MapProjection::plane`].
    #[must_use]
    pub fn place(&self, [x, y]: [f64; 2]) -> egui::Pos2 {
        let size = self.rect.size() * self.zoom;
        self.rect.center() + self.pan + egui::vec2(x as f32 * size.x, y as f32 * size.y)
    }

    #[must_use]
    pub fn pos(&self, point: Coordinates) -> egui::Pos2 {
        self.place(self.projection.plane(point))
    }

    /// Punkt Ziemi pod miejscem na ekranie; `None` poza mapą.
    #[must_use]
    pub fn point_at(&self, pos: egui::Pos2) -> Option<Coordinates> {
        let size = self.rect.size() * self.zoom;
        if size.x <= 0.0 || size.y <= 0.0 {
            return None;
        }
        let from_center = pos - self.rect.center() - self.pan;
        self.projection.point_at([
            f64::from(from_center.x / size.x),
            f64::from(from_center.y / size.y),
        ])
    }

    /// Przybliżona i przesunięta mapa na ekranie.
    #[must_use]
    pub fn bounds(&self) -> egui::Rect {
        egui::Rect::from_center_size(self.rect.center() + self.pan, self.rect.size() * self.zoom)
    }

    /// Linia po powierzchni Ziemi, przerwana na krawędzi mapy.
    pub fn lines(&self, points: &[Coordinates], stroke: egui::Stroke) -> Vec<egui::Shape> {
        self.shown(&self.projection.trace(points), stroke).collect()
    }

    /// Linie, które są już po projekcji.
    pub fn shown<'a>(
        &'a self,
        lines: &'a [Vec<[f64; 2]>],
        stroke: egui::Stroke,
    ) -> impl Iterator<Item = egui::Shape> + 'a {
        lines.iter().map(move |line| {
            let line = line.iter().map(|at| self.place(*at)).collect();
            egui::Shape::line(line, stroke)
        })
    }

    /// Siatka po projekcji; kolor wierzchołka zależy od jego wartości.
    pub fn mesh(&self, mesh: &PlaneMesh, color: impl Fn(f32) -> egui::Color32) -> egui::Shape {
        let mut shown = egui::Mesh::default();
        for (at, value) in mesh.positions.iter().zip(&mesh.values) {
            shown.colored_vertex(self.place(*at), color(*value));
        }
        shown.indices.clone_from(&mesh.indices);
        egui::Shape::mesh(shown)
    }
}
