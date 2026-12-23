// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Panorama pasma — konfiguracja kilku jednoczesnych pasków (podgląd kilku pasm naraz).
//!
//! * Lista pasków ([`BandmapConfig::panes`]) jest zapisywana w konfiguracji stacji z
//!   `#[serde(default)]`: plik bez tego pola wczytuje się jako jeden pasek „Auto (CAT)”, czyli
//!   dokładnie dotychczasowe zachowanie jednej panoramy.
//! * Liczba pasków jest ograniczona [`MAX_BANDMAP_PANES`] (czas klatki i czytelność UI); zawsze
//!   zostaje co najmniej jeden.
//! * Pasek „Auto” pokazuje pasmo VFO radia (bez CAT — pasmo formularza); pasek przypięty
//!   pokazuje swoje pasmo niezależnie od strojenia radia.

use crate::core::bandplan::{BandDefinition, get_band_by_freq, get_band_by_name};
use serde::{Deserialize, Serialize};

/// Najwięcej pasków panoramy jednocześnie.
pub const MAX_BANDMAP_PANES: usize = 4;
/// Dozwolone powiększenia skali (1× = całe pasmo).
pub const ZOOM_LEVELS: [u8; 4] = [1, 2, 4, 8];
/// Pasmo pokazywane, gdy ani VFO, ani formularz nie wskazują pasma krótkofalarskiego.
pub const FALLBACK_BAND: &str = "20m";

/// Źródło pasma paska.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BandSource {
    /// Podąża za pasmem VFO radia (bez CAT — za pasmem formularza QSO).
    #[default]
    Auto,
    /// Przypięte pasmo (nazwa z `core::bandplan::AMATEUR_BANDS`, np. `40m`).
    Fixed(String),
}

/// Jeden pasek panoramy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BandmapPane {
    /// Stały identyfikator (identyfikatory widżetów i okien nie zmieniają się po usunięciu
    /// innego paska).
    pub id: u32,
    pub source: BandSource,
    /// Powiększenie z [`ZOOM_LEVELS`].
    pub zoom: u8,
    /// Środek widocznego zakresu przy powiększeniu (`None` = środek pasma albo VFO).
    pub center_hz: Option<u64>,
    /// Pasek odpięty do pływającego okna.
    pub detached: bool,
}

impl Default for BandmapPane {
    fn default() -> Self {
        Self {
            id: 0,
            source: BandSource::Auto,
            zoom: 1,
            center_hz: None,
            detached: false,
        }
    }
}

/// Paski panoramy pasma zapisywane w konfiguracji stacji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BandmapConfig {
    pub panes: Vec<BandmapPane>,
    /// `v1.6.0` `1C.2`: panorama pomija filtr statusu listy klastra.
    pub ignore_status_filter: bool,
}

impl Default for BandmapConfig {
    fn default() -> Self {
        Self {
            panes: vec![BandmapPane::default()],
            ignore_status_filter: false,
        }
    }
}

/// Najmniejsze `id` paska, którego `taken` nie zgłasza zajętego (pasków jest najwyżej
/// [`MAX_BANDMAP_PANES`], więc wynik jest zawsze mały).
fn free_pane_id(taken: impl Fn(u32) -> bool) -> u32 {
    (0..=u32::MAX).find(|id| !taken(*id)).unwrap_or(0)
}

impl BandmapConfig {
    /// Porządkuje wczytaną konfigurację: co najmniej jeden i najwyżej
    /// [`MAX_BANDMAP_PANES`] pasków, unikalne `id`, znane pasma, dozwolone powiększenia i co
    /// najmniej jeden pasek w widoku głównym.
    pub fn normalize(&mut self) {
        self.panes.truncate(MAX_BANDMAP_PANES);
        if self.panes.is_empty() {
            self.panes = Self::default().panes;
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let original: std::collections::HashSet<u32> = self.panes.iter().map(|p| p.id).collect();
        for pane in &mut self.panes {
            if !seen.insert(pane.id) {
                // `10B.1b` (`B-10`): pierwsze wolne `id` zamiast `max + 1` — uszkodzony plik z
                // `u32::MAX` nie przepełnia licznika (panika w debug, kolizja okien w release).
                pane.id = free_pane_id(|id| seen.contains(&id) || original.contains(&id));
                seen.insert(pane.id);
            }
            if let BandSource::Fixed(name) = &pane.source {
                match get_band_by_name(name) {
                    Some(band) => pane.source = BandSource::Fixed(band.name.to_string()),
                    None => pane.source = BandSource::Auto,
                }
            }
            if !ZOOM_LEVELS.contains(&pane.zoom) {
                pane.zoom = 1;
                pane.center_hz = None;
            }
        }
        if self.panes.iter().all(|p| p.detached) {
            self.panes[0].detached = false;
        }
    }

    /// Czy można dodać kolejny pasek.
    #[must_use]
    pub fn can_add(&self) -> bool {
        self.panes.len() < MAX_BANDMAP_PANES
    }

    /// Dodaje pasek; `None` po osiągnięciu limitu.
    pub fn add_pane(&mut self, source: BandSource) -> Option<u32> {
        if !self.can_add() {
            return None;
        }
        // `B-10`: `max + 1` bez przepełnienia; przy `u32::MAX` — pierwsze wolne `id`.
        let id = self
            .panes
            .iter()
            .map(|p| p.id)
            .max()
            .map_or(Some(0), |max| max.checked_add(1))
            .unwrap_or_else(|| free_pane_id(|id| self.panes.iter().any(|p| p.id == id)));
        self.panes.push(BandmapPane {
            id,
            source,
            ..BandmapPane::default()
        });
        Some(id)
    }

    /// Usuwa pasek `id`; ostatniego paska nie da się usunąć. Gdy zostaną same odpięte
    /// paski, pierwszy wraca do widoku głównego.
    pub fn remove_pane(&mut self, id: u32) -> bool {
        if self.panes.len() <= 1 {
            return false;
        }
        let before = self.panes.len();
        self.panes.retain(|p| p.id != id);
        if self.panes.iter().all(|p| p.detached)
            && let Some(first) = self.panes.first_mut()
        {
            first.detached = false;
        }
        self.panes.len() != before
    }

    /// Pasek o identyfikatorze `id`.
    pub fn pane_mut(&mut self, id: u32) -> Option<&mut BandmapPane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    /// Liczba pasków w widoku głównym (nieodpiętych).
    #[must_use]
    pub fn docked_count(&self) -> usize {
        self.panes.iter().filter(|p| !p.detached).count()
    }
}

/// Pasmo pokazywane przez pasek: „Auto” — pasmo VFO, bez CAT pasmo formularza; przypięte —
/// zawsze swoje pasmo.
#[must_use]
pub fn resolve_band(source: &BandSource, vfo_hz: u64, form_band: &str) -> &'static BandDefinition {
    let fallback = || get_band_by_name(FALLBACK_BAND).expect("20m is in the band list");
    match source {
        BandSource::Fixed(name) => get_band_by_name(name).unwrap_or_else(fallback),
        BandSource::Auto => get_band_by_freq(vfo_hz)
            .or_else(|| get_band_by_name(form_band))
            .unwrap_or_else(fallback),
    }
}

/// Widoczny zakres `[min, max]` w Hz dla pasma, powiększenia i środka; okno nigdy nie
/// wychodzi poza pasmo. Bez zapisanego środka — VFO (gdy jest w paśmie), inaczej środek pasma.
#[must_use]
pub fn visible_range(
    band: &BandDefinition,
    zoom: u8,
    center_hz: Option<u64>,
    vfo_hz: u64,
) -> (u64, u64) {
    let (min, max) = (band.min_freq_hz, band.max_freq_hz);
    let zoom = u64::from(zoom.max(1));
    if zoom == 1 {
        return (min, max);
    }
    let span = ((max - min) / zoom).max(1);
    let in_band = |hz: u64| (min..=max).contains(&hz);
    let center = center_hz
        .filter(|hz| in_band(*hz))
        .or_else(|| in_band(vfo_hz).then_some(vfo_hz))
        .unwrap_or(min + (max - min) / 2);
    let start = center
        .saturating_sub(span / 2)
        .clamp(min, max.saturating_sub(span));
    (start, start + span)
}

/// Czy znacznik częstotliwości `hz` (VFO, split) należy do widocznego zakresu paska.
#[must_use]
pub fn marker_visible(range: (u64, u64), hz: u64) -> bool {
    hz != 0 && (range.0..=range.1).contains(&hz)
}

/// Następne powiększenie (`step` = +1 bliżej, −1 dalej) w granicach [`ZOOM_LEVELS`].
#[must_use]
pub fn step_zoom(zoom: u8, step: i8) -> u8 {
    let at = ZOOM_LEVELS.iter().position(|z| *z == zoom).unwrap_or(0);
    let next = if step >= 0 {
        (at + 1).min(ZOOM_LEVELS.len() - 1)
    } else {
        at.saturating_sub(1)
    };
    ZOOM_LEVELS[next]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v150_bandmap_panes_add_remove_and_hard_limit() {
        let mut cfg = BandmapConfig::default();
        assert_eq!(cfg.panes.len(), 1);
        assert_eq!(cfg.panes[0].source, BandSource::Auto);
        assert!(!cfg.remove_pane(0), "the last pane always stays");
        let a = cfg.add_pane(BandSource::Fixed("40m".into())).unwrap();
        let b = cfg.add_pane(BandSource::Fixed("15m".into())).unwrap();
        let c = cfg.add_pane(BandSource::Auto).unwrap();
        assert_eq!(cfg.panes.len(), MAX_BANDMAP_PANES);
        assert!(!cfg.can_add());
        assert_eq!(
            cfg.add_pane(BandSource::Fixed("10m".into())),
            None,
            "hard limit"
        );
        assert_eq!(cfg.panes.len(), MAX_BANDMAP_PANES);
        assert!(cfg.remove_pane(b));
        assert!(!cfg.remove_pane(b), "already removed");
        let ids: Vec<u32> = cfg.panes.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, a, c], "ids are stable after a removal");
        let d = cfg.add_pane(BandSource::Fixed("80m".into())).unwrap();
        assert!(!ids.contains(&d), "a new pane never reuses a live id");
        // Same odpięte paski: pierwszy pozostały wraca do widoku głównego.
        for pane in &mut cfg.panes {
            pane.detached = true;
        }
        assert!(cfg.remove_pane(0));
        assert_eq!(cfg.docked_count(), 1);
    }

    #[test]
    fn v150_bandmap_config_normalizes_and_loads_old_files_as_one_auto_pane() {
        // Plik konfiguracji sprzed panoramy wielopasmowej: brak pola = jeden pasek Auto.
        let old: BandmapConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old, BandmapConfig::default());
        let mut broken = BandmapConfig {
            panes: (0..7)
                .map(|n| BandmapPane {
                    id: 3,
                    source: BandSource::Fixed(if n == 1 { "13m".into() } else { "40M".into() }),
                    zoom: if n == 2 { 3 } else { 4 },
                    center_hz: Some(7_100_000),
                    detached: true,
                })
                .collect(),
            ignore_status_filter: false,
        };
        broken.normalize();
        assert_eq!(broken.panes.len(), MAX_BANDMAP_PANES);
        let mut ids: Vec<u32> = broken.panes.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), MAX_BANDMAP_PANES, "unique ids");
        assert_eq!(broken.panes[0].source, BandSource::Fixed("40m".into()));
        assert_eq!(broken.panes[1].source, BandSource::Auto, "unknown band");
        assert_eq!((broken.panes[2].zoom, broken.panes[2].center_hz), (1, None));
        assert_eq!(broken.docked_count(), 1, "one pane back in the main view");
        let mut empty = BandmapConfig {
            panes: Vec::new(),
            ignore_status_filter: false,
        };
        empty.normalize();
        assert_eq!(empty, BandmapConfig::default());
        let json = serde_json::to_string(&broken).unwrap();
        assert_eq!(
            serde_json::from_str::<BandmapConfig>(&json).unwrap(),
            broken
        );
    }

    #[test]
    fn v150_bandmap_band_resolution_range_and_markers() {
        // Auto: pasmo VFO; bez CAT — formularz; przypięte — niezależnie od VFO.
        assert_eq!(
            resolve_band(&BandSource::Auto, 14_025_000, "40m").name,
            "20m"
        );
        assert_eq!(resolve_band(&BandSource::Auto, 0, "40m").name, "40m");
        assert_eq!(resolve_band(&BandSource::Auto, 0, "?").name, FALLBACK_BAND);
        let fixed = BandSource::Fixed("15m".into());
        assert_eq!(resolve_band(&fixed, 14_025_000, "20m").name, "15m");
        // Powiększenie: zakres w paśmie, wokół VFO albo zapisanego środka.
        let band = resolve_band(&BandSource::Fixed("20m".into()), 0, "");
        assert_eq!(
            visible_range(band, 1, None, 0),
            (band.min_freq_hz, band.max_freq_hz)
        );
        let (lo, hi) = visible_range(band, 4, None, 14_200_000);
        assert!(lo <= 14_200_000 && 14_200_000 <= hi);
        assert_eq!(hi - lo, (band.max_freq_hz - band.min_freq_hz) / 4);
        let edge = visible_range(band, 8, Some(band.min_freq_hz), 0);
        assert_eq!(edge.0, band.min_freq_hz, "the window stays inside the band");
        let edge = visible_range(band, 8, Some(band.max_freq_hz), 0);
        assert_eq!(edge.1, band.max_freq_hz);
        assert!(marker_visible((14_000_000, 14_350_000), 14_025_000));
        assert!(!marker_visible((7_000_000, 7_200_000), 14_025_000));
        assert!(!marker_visible((0, 7_200_000), 0), "no VFO");
        assert_eq!(step_zoom(1, -1), 1);
        assert_eq!(step_zoom(1, 1), 2);
        assert_eq!(step_zoom(8, 1), 8);
        assert_eq!(step_zoom(5, 1), 2, "an invalid level restarts at 1x");
    }

    /// `10B.1b` (`B-10`): uszkodzony plik z `"id": 4294967295` (i duplikatami) nie przepełnia
    /// licznika `id` w `normalize()` ani w `add_pane()` — `id` pozostają unikalne.
    #[test]
    fn b_10_max_pane_id_does_not_overflow() {
        let pane = |id: u32| BandmapPane {
            id,
            ..BandmapPane::default()
        };
        let mut config = BandmapConfig {
            panes: vec![pane(u32::MAX), pane(u32::MAX), pane(0)],
            ignore_status_filter: false,
        };
        config.normalize();
        let mut ids: Vec<u32> = config.panes.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3, "unique ids: {:?}", config.panes);
        let added = config.add_pane(BandSource::Auto).expect("room for a pane");
        assert!(!config.panes[..3].iter().any(|p| p.id == added), "{added}");
        let mut all: Vec<u32> = config.panes.iter().map(|p| p.id).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 4);
        // Zwykła konfiguracja: `add_pane` dalej daje `max + 1`.
        let mut plain = BandmapConfig {
            panes: vec![pane(0), pane(2)],
            ignore_status_filter: false,
        };
        assert_eq!(plain.add_pane(BandSource::Auto), Some(3));
    }
}
