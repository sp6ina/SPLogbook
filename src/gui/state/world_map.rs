// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

/// Stan interaktywnej mapy świata i warstw nawigacyjnych (wiązka anteny, kompas).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldMapState {
    pub show_window: bool,
    pub show_beam_lobe: bool,
    pub show_compass: bool,
    /// Siatka pól Maidenhead.
    pub show_grid: bool,
    pub beamwidth_deg: f32,
    /// Płótno mapy z ostatniej klatki (cały obszar pod paskiem narzędzi).
    pub last_canvas: Option<eframe::egui::Rect>,
    /// Prostokąt rzutu `2:1` z ostatniej klatki (wewnątrz płótna).
    pub last_map_rect: Option<eframe::egui::Rect>,
    /// QSO markers aggregated per locator, rebuilt only when the log revision changes.
    pub markers: Vec<QsoMarker>,
    pub markers_key: Option<(String, u64)>,
    /// Kształty warstwy bazowej z ostatniego zbudowania (F-03).
    pub base_layer: MapBaseLayer,
}

/// Wszystko, od czego zależy warstwa bazowa mapy (F-03).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapBaseKey {
    pub canvas: eframe::egui::Rect,
    pub zoom: f32,
    pub pan: eframe::egui::Vec2,
    pub colors: crate::gui::theme::MapColors,
    pub show_grid: bool,
    pub pixels_per_point: f32,
}

/// Pamięć warstwy bazowej mapy: kształty są budowane ponownie tylko po zmianie klucza (F-03).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MapBaseLayer {
    key: Option<MapBaseKey>,
    shapes: Vec<eframe::egui::Shape>,
    /// Liczba zbudowań warstwy (diagnostyka i testy trafień w pamięć).
    pub builds: u64,
}

impl MapBaseLayer {
    /// Kształty dla `key`: z pamięci, gdy klucz się nie zmienił, inaczej z `build`.
    pub fn get_or_build(
        &mut self,
        key: MapBaseKey,
        build: impl FnOnce() -> Vec<eframe::egui::Shape>,
    ) -> &[eframe::egui::Shape] {
        if self.key != Some(key) {
            self.shapes = build();
            self.key = Some(key);
            self.builds += 1;
        }
        &self.shapes
    }
}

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
            beamwidth_deg: 50.0,
            last_canvas: None,
            last_map_rect: None,
            markers: Vec::new(),
            markers_key: None,
            base_layer: MapBaseLayer::default(),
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
        assert_eq!(state.beamwidth_deg, 50.0);

        let new_state = WorldMapState::new();
        assert_eq!(new_state, state);
    }
}
