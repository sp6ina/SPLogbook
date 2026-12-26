// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Warstwa kwadratów lokatora na obu mapach (`v1.6.0` #4, `4A`): słyszane przez WSJT-X / JTDX
//! albo zrobione w dzienniku. Komórki są liczone tylko po zmianie danych, ustawień albo widoku.

use crate::core::awards::Sponsor;
use crate::core::awards::views::SlotStatus;
use crate::core::geo::Coordinates;
use crate::core::i18n::{Msg, key, tr};
use crate::core::map_projection::{Edges, MapProjection, PlaneMesh, SurfaceMesh};
use crate::core::station::{AppConfig, SquareLayer, WorldMapSettings};
use crate::core::worked_squares::Square;
use crate::gui::app::SpLogApp;
use crate::gui::callers_panel::fit_choice;
use crate::gui::map_layers::text_shape;
use crate::gui::map_view::MapView;
use crate::gui::qso_entry::STANDARD_BANDS;
use crate::gui::state::Tile;
use crate::gui::state::callers::WsjtxView;
use crate::gui::theme::{ColorExt, MapColors, Palette};
use eframe::egui;
use std::collections::BTreeMap;

/// Najwięcej komórek na mapie; gdy kwadratów jest więcej, łączą się w pola.
pub const MAX_CELLS: usize = 2_000;
/// Węższe kwadraty (w punktach ekranu) łączą się w pola dwuznakowe.
const LEAST_WIDTH: f32 = 6.0;
/// Od takiej szerokości w komórce mieści się liczba stacji.
const TEXT_WIDTH: f32 = 20.0;
/// Znak słyszanego, a niezrobionego kwadratu w opisie, z wbudowanych czcionek.
pub(crate) const WANTED: &str = "♦";
/// Najwięcej znaków w podpowiedzi.
const TIP_CALLS: usize = 8;

/// Komórka warstwy: kwadrat (`JO81`) albo pole (`JO`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    /// Stacje słyszane w wybranym czasie, od ostatniej.
    pub calls: Vec<String>,
    pub best_snr: Option<i32>,
    /// Stan w dzienniku na paśmie warstwy; w polu najlepszy z kwadratów. `None`: dziennik się
    /// wczytuje albo pasmo nie jest wybrane.
    pub log: Option<SlotStatus>,
    /// Kwadraty słyszane teraz, a niezrobione na tym paśmie.
    pub wanted: usize,
    place: [f64; 2],
}

/// Od czego zależą komórki.
#[derive(Debug, Clone, PartialEq)]
pub struct CellsKey {
    layer: SquareLayer,
    minutes: u32,
    band: String,
    heard: u64,
    /// Bez okna czasu komórki nie zmieniają się same.
    now_minute: i64,
    journal: String,
    log: u64,
    fields: bool,
    projection: MapProjection,
}

/// Komórki po projekcji.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cells {
    pub cells: BTreeMap<String, Cell>,
    /// Komórki są polami: kwadraty są za małe albo jest ich za dużo.
    pub fields: bool,
    /// Siatki według rodzaju: słyszane (nasycenie 0..1), zrobione, potwierdzone.
    heard: PlaneMesh,
    worked: PlaneMesh,
    confirmed: PlaneMesh,
    outlines: Vec<Vec<[f64; 2]>>,
}

/// Od czego zależą kształty na ekranie.
pub type ShapesKey = (u64, MapView, MapColors);

fn rank(status: SlotStatus) -> u8 {
    match status {
        SlotStatus::Needed => 0,
        SlotStatus::Worked => 1,
        SlotStatus::Confirmed => 2,
    }
}

/// Rogi komórki: południowo-zachodni i rozmiar w stopniach.
fn bounds(name: &str) -> Option<(f64, f64, f64, f64)> {
    if name.len() == 2 {
        let (lat, lon) = Square::of(&format!("{name}00"))?.corner();
        return Some((lat, lon, 10.0, 20.0));
    }
    let (lat, lon) = Square::of(name)?.corner();
    Some((lat, lon, 1.0, 2.0))
}

impl Cells {
    fn new(squares: BTreeMap<Square, Cell>, fields: bool, projection: &MapProjection) -> Self {
        let fields = fields || squares.len() > MAX_CELLS;
        let mut cells: BTreeMap<String, Cell> = BTreeMap::new();
        for (square, cell) in squares {
            if !fields {
                cells.insert(square.name(), cell);
                continue;
            }
            let field = cells.entry(square.field()).or_default();
            for call in cell.calls {
                if !field.calls.contains(&call) {
                    field.calls.push(call);
                }
            }
            field.best_snr = field.best_snr.max(cell.best_snr);
            field.log = match (field.log, cell.log) {
                (Some(a), Some(b)) => Some(if rank(b) > rank(a) { b } else { a }),
                (a, b) => a.or(b),
            };
            field.wanted += cell.wanted;
        }
        let mut surfaces: [SurfaceMesh; 3] = Default::default();
        let mut outlines = Vec::new();
        for (name, cell) in &mut cells {
            let Some((lat, lon, high, wide)) = bounds(name) else {
                continue;
            };
            cell.place = projection.plane(Coordinates::new(lat + high / 2.0, lon + wide / 2.0));
            let corners = [
                Coordinates::new(lat, lon),
                Coordinates::new(lat, lon + wide),
                Coordinates::new(lat + high, lon + wide),
                Coordinates::new(lat + high, lon),
            ];
            let (kind, value) = match cell.log {
                Some(SlotStatus::Confirmed) if cell.calls.is_empty() => (2, 1.0),
                Some(SlotStatus::Worked) if cell.calls.is_empty() => (1, 1.0),
                _ if cell.calls.is_empty() => continue,
                _ => (0, saturation(cell.calls.len())),
            };
            let surface = &mut surfaces[kind];
            let first = surface.vertices.len() as u32;
            surface
                .vertices
                .extend(corners.map(|corner| (corner, value)));
            let triangles = [[0, 1, 2], [0, 2, 3]];
            (surface.triangles).extend(triangles.map(|t| t.map(|corner| first + corner)));
            let ring = [corners[0], corners[1], corners[2], corners[3], corners[0]];
            for side in ring.windows(2) {
                outlines.extend(projection.trace(side));
            }
        }
        let [heard, worked, confirmed] = surfaces.map(|s| projection.mesh(&s, Edges::Chart));
        Self {
            cells,
            fields,
            heard,
            worked,
            confirmed,
            outlines,
        }
    }

    /// Nazwa komórki pod punktem Ziemi.
    #[must_use]
    pub fn at(&self, point: Coordinates) -> Option<&str> {
        let square = Square::at(point)?;
        let name = if self.fields {
            square.field()
        } else {
            square.name()
        };
        self.cells
            .get_key_value(&name)
            .map(|(name, _)| name.as_str())
    }

    fn shapes(
        &self,
        painter: &egui::Painter,
        view: &MapView,
        palette: &Palette,
    ) -> Vec<egui::Shape> {
        let map = palette.map;
        let mut shapes = vec![
            view.mesh(&self.worked, |_| map.qso_marker.alpha(70)),
            view.mesh(&self.confirmed, |_| map.qso_marker_confirmed.alpha(130)),
            view.mesh(&self.heard, |value| {
                palette.accent.alpha((value * 200.0) as u8)
            }),
        ];
        let line = egui::Stroke::new(0.8_f32, map.compass_text.alpha(120));
        shapes.extend(view.shown(&self.outlines, line));
        let wide = cell_width(view, if self.fields { 20.0 } else { 2.0 });
        for cell in self.cells.values() {
            let pos = view.place(cell.place);
            // Znaki, które czytelnik rozpozna także bez koloru: ptaszek, kreska, romb i liczba.
            let mark = match cell.log {
                _ if wide < TEXT_WIDTH => None,
                _ if !cell.calls.is_empty() => Some(cell.calls.len().to_string()),
                Some(SlotStatus::Confirmed) => Some("✔".to_string()),
                Some(SlotStatus::Worked) => Some("–".to_string()),
                _ => None,
            };
            if cell.wanted > 0 {
                let at = pos - egui::vec2(0.0, if mark.is_some() { 7.0 } else { 0.0 });
                let points = [(0.0, -4.0), (4.0, 0.0), (0.0, 4.0), (-4.0, 0.0)];
                let points = points.map(|(x, y)| at + egui::vec2(x, y)).to_vec();
                let edge = egui::Stroke::new(1.0_f32, map.ocean);
                shapes.push(egui::Shape::convex_polygon(points, palette.warning, edge));
            }
            if let Some(mark) = mark {
                let at = pos + egui::vec2(0.0, if cell.wanted > 0 { 5.0 } else { 0.0 });
                shapes.extend(text_shape(painter, at, &mark, 9.0, map.compass_text));
            }
        }
        shapes
    }
}

/// Nasycenie rośnie z liczbą stacji i kończy się na ośmiu.
fn saturation(stations: usize) -> f32 {
    0.25 + 0.75 * (stations.min(8) as f32 / 8.0)
}

/// Szerokość `degrees` stopni długości na ekranie, na równiku.
fn cell_width(view: &MapView, degrees: f32) -> f32 {
    view.rect.width() * view.zoom * degrees / 360.0
}

/// Pasmo warstwy: wybrane albo pasmo wpisu.
fn layer_band_of(config: &AppConfig, entry_band: &str) -> String {
    let chosen = config.world_map.squares_band.trim();
    let band = if chosen.is_empty() {
        entry_band.trim()
    } else {
        chosen
    };
    band.to_ascii_lowercase()
}

pub(crate) fn layer_band(app: &SpLogApp) -> String {
    layer_band_of(&app.config, app.entry.live_band())
}

/// Liczy i rysuje warstwę; zwraca nazwę komórki pod kursorem.
pub(crate) fn draw(
    app: &mut SpLogApp,
    painter: &egui::Painter,
    view: &MapView,
    clip: egui::Rect,
    palette: &Palette,
    pointer: Option<egui::Pos2>,
) -> Option<String> {
    let settings = &app.config.world_map;
    let layer = settings.squares;
    if layer == SquareLayer::Off {
        return None;
    }
    let minutes = settings.squares_minutes;
    let band = layer_band(app);
    let now = app.feeds.clock.now().unix;
    let journal = app.active_journal.id.clone();
    let key = CellsKey {
        layer,
        minutes,
        heard: app.digital.wsjtx.squares.version(),
        now_minute: if minutes == 0 { 0 } else { now.div_euclid(60) },
        journal: journal.clone(),
        log: app.cluster.needed.version(&journal),
        fields: cell_width(view, 2.0) < LEAST_WIDTH,
        projection: view.projection,
        band: band.clone(),
    };
    let state = &mut app.world_map;
    let (heard, needed) = (&app.digital.wsjtx.squares, &app.cluster.needed);
    let (fields, projection) = (key.fields, key.projection);
    state.squares.refresh(key, || {
        let since = (minutes > 0).then(|| now - i64::from(minutes) * 60);
        let snapshot = needed.snapshot(&journal);
        let worked = snapshot.map(|snapshot| snapshot.squares());
        let mut squares: BTreeMap<Square, Cell> = BTreeMap::new();
        if let Some(worked) = worked.filter(|_| layer == SquareLayer::Worked) {
            for (square, status) in worked.on_band(&band, Sponsor::Any) {
                squares.entry(square).or_default().log = Some(status);
            }
        }
        for found in heard.since(since, Some(&band)) {
            let status = worked.map(|worked| worked.status(&band, found.square, Sponsor::Any));
            let wanted = status == Some(SlotStatus::Needed);
            // W widoku dziennika zrobiony kwadrat zostaje „zrobiony”, choć teraz go słychać.
            if layer == SquareLayer::Worked && !wanted {
                continue;
            }
            let cell = squares.entry(found.square).or_default();
            cell.calls = found.calls;
            cell.best_snr = Some(found.best_snr);
            cell.log = status;
            cell.wanted = usize::from(wanted);
        }
        Cells::new(squares, fields, &projection)
    });
    let cells = state.squares.value();
    let shapes_key = (state.squares.builds, *view, palette.map);
    (state.square_shapes).refresh(shapes_key, || cells.shapes(painter, view, palette));
    let painter = painter.with_clip_rect(clip.intersect(view.bounds()));
    painter.extend(state.square_shapes.value().iter().cloned());
    cells.at(view.point_at(pointer?)?).map(str::to_string)
}

/// Podpowiedź komórki pod kursorem.
pub(crate) fn tip(app: &SpLogApp, response: &egui::Response, name: &str) {
    let Some(cell) = app.world_map.squares.value().cells.get(name) else {
        return;
    };
    let (band, lang) = (layer_band(app), app.lang());
    response.clone().on_hover_ui_at_pointer(|ui| {
        for line in cell_lines(name, cell, &band, lang) {
            ui.label(line);
        }
    });
}

/// Kliknięcie w komórkę: lista stacji pokazuje tylko ten kwadrat na tym paśmie. `false`, gdy nikogo
/// w niej nie słychać.
pub(crate) fn show_stations(app: &mut SpLogApp, name: &str) -> bool {
    let cells = &app.world_map.squares.value().cells;
    if cells.get(name).is_none_or(|cell| cell.calls.is_empty()) {
        return false;
    }
    let callers = &mut app.digital.wsjtx.callers;
    callers.square = Some((
        name.to_string(),
        layer_band_of(&app.config, app.entry.live_band()),
    ));
    callers.view = WsjtxView::Stations;
    app.open_tile(Tile::Wsjtx);
    true
}

/// Zdanie dla czytnika ekranu: ile komórek słychać i ile z nich brakuje w dzienniku.
pub(crate) fn summary(app: &SpLogApp) -> Option<String> {
    if app.config.world_map.squares == SquareLayer::Off {
        return None;
    }
    let cells = app.world_map.squares.value().cells.values();
    let (mut heard, mut wanted) = (0, 0);
    for cell in cells {
        heard += usize::from(!cell.calls.is_empty());
        wanted += cell.wanted;
    }
    let text = Msg::new(key::MAP_SQUARES_SUMMARY).arg("band", layer_band(app));
    Some(
        text.arg("heard", heard)
            .arg("wanted", wanted)
            .text(app.lang()),
    )
}

/// Opis komórki: lokator, liczba stacji, najlepszy SNR, znaki i stan w dzienniku.
pub(crate) fn cell_lines(
    name: &str,
    cell: &Cell,
    band: &str,
    lang: crate::core::i18n::Language,
) -> Vec<String> {
    let mut lines = vec![format!("{name} · {band}")];
    if !cell.calls.is_empty() {
        let heard = Msg::new(key::MAP_SQUARES_HEARD).arg("n", cell.calls.len());
        let snr = cell.best_snr.unwrap_or_default();
        lines.push(heard.arg("snr", format!("{snr:+}")).text(lang));
        let calls: Vec<&str> = cell
            .calls
            .iter()
            .map(String::as_str)
            .take(TIP_CALLS)
            .collect();
        let more = if cell.calls.len() > TIP_CALLS {
            "…"
        } else {
            ""
        };
        lines.push(format!("{}{more}", calls.join(", ")));
    }
    let log = match cell.log {
        None => key::MAP_SQUARES_LOG_UNKNOWN,
        Some(SlotStatus::Needed) => key::MAP_SQUARES_LOG_NEW,
        Some(SlotStatus::Worked) => key::MAP_SQUARES_LOG_WORKED,
        Some(SlotStatus::Confirmed) => key::MAP_SQUARES_LOG_CONFIRMED,
    };
    lines.push(tr(log, lang).to_string());
    if !cell.calls.is_empty() {
        lines.push(tr(key::MAP_SQUARES_CLICK, lang).to_string());
    }
    lines
}

/// Ustawienia warstwy na pasku mapy.
pub(crate) fn controls(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let before = app.config.world_map.clone();
    let settings = &mut app.config.world_map;
    let name = tr(key::MAP_SQUARES, lang);
    let layers = [
        (SquareLayer::Off, key::MAP_SQUARES_OFF),
        (SquareLayer::Heard, key::MAP_SQUARES_LAYER_HEARD),
        (SquareLayer::Worked, key::MAP_SQUARES_LAYER_WORKED),
    ];
    let text = |layer| layers.iter().find(|(known, _)| *known == layer);
    let chosen = text(settings.squares).map_or(name, |(_, text)| tr(*text, lang));
    fit_choice(ui, name, chosen);
    ui.label(name);
    let combo = egui::ComboBox::from_id_salt("map_squares")
        .selected_text(chosen)
        .show_ui(ui, |ui| {
            for (layer, text) in layers {
                ui.selectable_value(&mut settings.squares, layer, tr(text, lang));
            }
        });
    crate::gui::a11y::named(combo.response, name);
    if settings.squares != SquareLayer::Off {
        let time = |minutes| match minutes {
            0 => tr(key::MAP_SQUARES_SINCE_START, lang).to_string(),
            n => Msg::new(key::MAP_SQUARES_MINUTES).arg("n", n).text(lang),
        };
        let shown = time(settings.squares_minutes);
        fit_choice(ui, "", &shown);
        let combo = egui::ComboBox::from_id_salt("map_squares_time")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for minutes in WorldMapSettings::SQUARES_MINUTES {
                    let chosen = &mut settings.squares_minutes;
                    ui.selectable_value(chosen, minutes, time(minutes));
                }
            });
        crate::gui::a11y::named(combo.response, tr(key::MAP_SQUARES_TIME, lang));
        let auto = tr(key::MAP_SQUARES_ENTRY_BAND, lang);
        let shown = match settings.squares_band.as_str() {
            "" => auto,
            band => band,
        };
        fit_choice(ui, "", shown);
        let combo = egui::ComboBox::from_id_salt("map_squares_band")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                let chosen = &mut settings.squares_band;
                ui.selectable_value(chosen, String::new(), auto);
                for band in STANDARD_BANDS {
                    ui.selectable_value(chosen, band.to_string(), band);
                }
            });
        crate::gui::a11y::named(combo.response, tr(key::QSO_BAND, lang));
        let legend = format!("{WANTED} {}", tr(key::MAP_SQUARES_WANTED, lang));
        ui.label(egui::RichText::new(legend).small());
    }
    if app.config.world_map != before {
        app.save_station_config();
    }
}
