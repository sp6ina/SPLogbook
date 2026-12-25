// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::geo::Coordinates;
use crate::core::map_point::CountryGuess;
use crate::core::map_projection::MapProjection;
use crate::gui::map_layers::{BeamPlane, MapSurface, NightPlane, RoutePlane, SectorPlane};
use crate::gui::map_squares::{Cells, CellsKey, ShapesKey};
use crate::gui::map_view::MapView;

/// Wartość z pamięci: liczona od nowa tylko po zmianie klucza (F-03).
#[derive(Debug, Clone, PartialEq)]
pub struct Kept<K, V> {
    key: Option<K>,
    value: V,
    /// Ile razy była liczona (diagnostyka i testy trafień w pamięć).
    pub builds: u64,
}

impl<K, V: Default> Default for Kept<K, V> {
    fn default() -> Self {
        Self {
            key: None,
            value: V::default(),
            builds: 0,
        }
    }
}

impl<K: PartialEq, V> Kept<K, V> {
    pub fn refresh(&mut self, key: K, build: impl FnOnce() -> V) {
        if self.key.as_ref() != Some(&key) {
            self.value = build();
            self.key = Some(key);
            self.builds += 1;
        }
    }

    pub const fn value(&self) -> &V {
        &self.value
    }
}

/// Położenie na mapie jak w [`MapProjection::plane`].
type Place = [f64; 2];

/// Stan interaktywnej mapy świata i warstw nawigacyjnych (wiązka anteny, kompas).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldMapState {
    pub show_window: bool,
    pub show_beam_lobe: bool,
    pub show_compass: bool,
    /// Siatka pól Maidenhead.
    pub show_grid: bool,
    /// Płótno mapy z ostatniej klatki (cały obszar pod paskiem narzędzi).
    pub last_canvas: Option<eframe::egui::Rect>,
    /// Prostokąt rzutu z ostatniej klatki (wewnątrz płótna).
    pub last_map_rect: Option<eframe::egui::Rect>,
    /// Widok z ostatniej klatki.
    pub last_view: Option<MapView>,
    /// QSO markers aggregated per locator, rebuilt only when the log revision changes.
    pub markers: Vec<QsoMarker>,
    pub markers_key: Option<(String, u64)>,
    /// Otwarta karta punktu.
    pub card: Option<MapCard>,
    /// Lądy po projekcji.
    pub surface: Kept<MapProjection, MapSurface>,
    /// Kształty warstwy bazowej z ostatniego zbudowania (F-03).
    pub base_layer: Kept<MapBaseKey, Vec<eframe::egui::Shape>>,
    /// Noc: minuta i projekcja, a potem jej kształty na ekranie.
    pub night: Kept<(i64, MapProjection), NightPlane>,
    pub night_shapes: Kept<NightKey, Vec<eframe::egui::Shape>>,
    /// Miejsca spotów (wersja listy) i znaczników QSO (dziennik i jego wersja).
    pub spot_places: Kept<(u64, MapProjection), Vec<Option<Place>>>,
    pub marker_places: Kept<(Option<(String, u64)>, MapProjection), Vec<Place>>,
    pub beam: Kept<(Coordinates, f64, f64, MapProjection), BeamPlane>,
    pub route: Kept<(Coordinates, Coordinates, MapProjection), RoutePlane>,
    /// „Kto mnie słyszy”: znaki (wersja wyboru) i zaznaczony kierunek.
    pub heard_places: Kept<(u64, MapProjection), Vec<Place>>,
    pub heard_shapes: Kept<(u64, MapView, crate::gui::theme::MapColors), Vec<eframe::egui::Shape>>,
    pub sector: Kept<(Coordinates, usize, MapProjection), SectorPlane>,
    /// Kwadraty lokatora: komórki po projekcji i ich kształty na ekranie.
    pub squares: Kept<CellsKey, Cells>,
    pub square_shapes: Kept<ShapesKey, Vec<eframe::egui::Shape>>,
}

/// Karta wskazanego punktu mapy.
#[derive(Debug, Clone, PartialEq)]
pub struct MapCard {
    pub at: Coordinates,
    /// Pole lokatora; poprawny lokator przenosi punkt.
    pub locator: String,
    pub country: CountryGuess,
    /// Karta otwarta z klawiatury dostaje fokus.
    pub focus: bool,
}

/// Wszystko, od czego zależy warstwa bazowa mapy (F-03).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapBaseKey {
    pub view: MapView,
    pub colors: crate::gui::theme::MapColors,
    pub show_grid: bool,
    pub pixels_per_point: f32,
    pub unit: &'static str,
    pub language: crate::core::i18n::Language,
}

/// Minuta, widok i kolory, dla których narysowano noc.
pub type NightKey = (i64, MapView, crate::gui::theme::MapColors);

/// One locator on the map: its centre, whether any QSO there is LoTW-confirmed and the
/// most recent callsign for the tooltip.
#[derive(Debug, Clone, PartialEq)]
pub struct QsoMarker {
    pub latitude: f64,
    pub longitude: f64,
    pub confirmed: bool,
    pub callsign: String,
}

impl WorldMapState {
    /// Rebuilds the marker cache when the journal or its revision changed. Rows come from
    /// the journal's `LogIndex` (`v1.5.0` #5) in newest-first order, so the first QSO of a
    /// locator names the tooltip; the whole journal is used also under an advanced filter
    /// (H-17). The locator text, LoTW `Y`/`V` and the callsign are those of the stored row.
    pub fn refresh_markers(
        &mut self,
        journal_id: &str,
        revision: u64,
        index: Option<&crate::core::log_index::LogIndex>,
    ) {
        use crate::core::log_index::flags;
        if self
            .markers_key
            .as_ref()
            .is_some_and(|(j, r)| j == journal_id && *r == revision)
        {
            return;
        }
        self.markers.clear();
        let Some(index) = index else {
            // Dziennik jeszcze się ładuje: brak znaczników, bez zapamiętania klucza.
            self.markers_key = None;
            return;
        };
        let interners = index.interners();
        // Każdy lokator interneru liczony raz: klucz (po `trim` i wielkich literach) i środek.
        let mut key_ids: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let grids: Vec<Option<(usize, Option<crate::core::geo::Coordinates>)>> =
            (0..interners.grid.len())
                .map(|id| {
                    let grid = interners.grid.value(id as u32);
                    if grid.len() < 4 {
                        return None;
                    }
                    let key = grid.trim().to_ascii_uppercase();
                    let next = key_ids.len();
                    let key_id = *key_ids.entry(key).or_insert(next);
                    Some((key_id, crate::core::geo::locator_to_coordinates(&grid).ok()))
                })
                .collect();
        let mut slots: Vec<Option<usize>> = vec![None; key_ids.len()];
        for entry in index.entries() {
            let Some(Some((key_id, coords))) = grids.get(entry.grid as usize) else {
                continue;
            };
            let confirmed = entry.flags & (flags::LOTW_Y | flags::LOTW_V) != 0;
            if let Some(slot) = slots[*key_id] {
                if let Some(marker) = self.markers.get_mut(slot) {
                    marker.confirmed |= confirmed;
                }
                continue;
            }
            let Some(c) = coords else {
                continue;
            };
            slots[*key_id] = Some(self.markers.len());
            self.markers.push(QsoMarker {
                latitude: c.latitude,
                longitude: c.longitude,
                confirmed,
                callsign: interners.call.value(entry.call),
            });
        }
        self.markers_key = Some((journal_id.to_string(), revision));
    }
}

impl Default for WorldMapState {
    fn default() -> Self {
        Self {
            show_window: false,
            show_beam_lobe: true,
            show_compass: true,
            show_grid: false,
            last_canvas: None,
            last_map_rect: None,
            last_view: None,
            markers: Vec::new(),
            markers_key: None,
            card: None,
            surface: Kept::default(),
            base_layer: Kept::default(),
            night: Kept::default(),
            night_shapes: Kept::default(),
            spot_places: Kept::default(),
            marker_places: Kept::default(),
            beam: Kept::default(),
            route: Kept::default(),
            heard_places: Kept::default(),
            heard_shapes: Kept::default(),
            sector: Kept::default(),
            squares: Kept::default(),
            square_shapes: Kept::default(),
        }
    }
}

impl WorldMapState {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = WorldMapState::default();
        assert!(!state.show_window);
        assert!(state.show_beam_lobe);
        assert!(state.show_compass);
        assert!(!state.show_grid);

        let new_state = WorldMapState::new();
        assert_eq!(new_state, state);
    }
}
