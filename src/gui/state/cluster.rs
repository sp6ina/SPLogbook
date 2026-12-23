// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cluster::aggregator::SpotAggregator;
use crate::cluster::telnet::ClusterEvent;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotBadgeKind {
    NewDxcc,
    NewBand,
    /// Kraj zrobiony, ale jeszcze nigdy tą emisją.
    NewMode,
    /// Ta stacja jest już w dzienniku na tym paśmie i tą emisją.
    Worked,
    Standard,
}

impl SpotBadgeKind {
    /// Nazwa odznaki przekazywana pluginom (`on_spot_badge`).
    pub const fn id(self) -> &'static str {
        match self {
            SpotBadgeKind::NewDxcc => "new_dxcc",
            SpotBadgeKind::NewBand => "new_band",
            SpotBadgeKind::NewMode => "new_mode",
            SpotBadgeKind::Worked => "worked",
            SpotBadgeKind::Standard => "standard",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            SpotBadgeKind::NewDxcc => " ⭐",
            SpotBadgeKind::NewBand => " ✨",
            SpotBadgeKind::NewMode => " ◆",
            SpotBadgeKind::Worked => " ✓",
            SpotBadgeKind::Standard => "",
        }
    }

    pub fn color(self, palette: &crate::gui::theme::Palette) -> eframe::egui::Color32 {
        match self {
            SpotBadgeKind::NewDxcc => palette.accent_alt,
            SpotBadgeKind::NewBand => palette.success,
            SpotBadgeKind::NewMode => palette.info,
            SpotBadgeKind::Worked => palette.dupe,
            SpotBadgeKind::Standard => palette.accent,
        }
    }
}

pub struct ClusterState {
    /// Spoty ze wszystkich źródeł (agregator `v1.6.0` #1): odczyt jak z `[DxSpot]`, a każda
    /// zmiana przez agregator, który pilnuje limitów i podnosi wersję listy
    /// (`spots.version()`, `10B.1b`, `B-14`) — po jej zmianie przebudowuje się indeks pasków
    /// panoramy.
    pub spots: SpotAggregator,
    pub badge_cache: HashMap<String, SpotBadgeKind>,
    pub connected: bool,
    pub connecting: bool,
    pub status_text: String,
    pub show_filter_sidebar: bool,
    pub search_query: String,
    pub filter_band_selection: String,
    pub filter_mode_selection: String,
    pub filter_status: String,
    pub filter_source: String,
    pub filter_pota_sota_only: bool,
    pub show_add_cluster_dialog: bool,
    pub new_cluster_name: String,
    pub new_cluster_host: String,
    pub new_cluster_port: u16,
    pub event_rx: Option<std::sync::mpsc::Receiver<ClusterEvent>>,
    pub stop_tx: Option<tokio::sync::watch::Sender<bool>>,
    pub cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// Rozpoznanie węzła i polecenia spotów skimmerów RBN w bieżącym połączeniu.
    pub skimmer_control: crate::cluster::skimmer_node::SkimmerControl,
    /// F-08: poller spotów POTA/SOTA działający według ustawień spotów.
    pub award_poller: Option<crate::cluster::award_spots::AwardSpotPoller>,
    /// F-08: ostatni błąd pobrania spotów (usługa, opis), czyszczony po udanym pobraniu.
    pub award_last_error: Option<(crate::cluster::award_spots::AwardProgram, String)>,
}

impl Default for ClusterState {
    fn default() -> Self {
        Self {
            spots: SpotAggregator::new(),
            badge_cache: HashMap::new(),
            connected: false,
            connecting: false,
            status_text: String::new(),
            show_filter_sidebar: false,
            search_query: String::new(),
            filter_band_selection: "ALL".to_string(),
            filter_mode_selection: "ALL".to_string(),
            filter_status: "ALL".to_string(),
            filter_source: "ALL".to_string(),
            filter_pota_sota_only: false,
            show_add_cluster_dialog: false,
            new_cluster_name: String::new(),
            new_cluster_host: String::new(),
            new_cluster_port: 7300,
            event_rx: None,
            stop_tx: None,
            cmd_tx: None,
            skimmer_control: crate::cluster::skimmer_node::SkimmerControl::default(),
            award_poller: None,
            award_last_error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_state_default() {
        let state = ClusterState::default();
        assert_eq!(state.spots.len(), 0);
        assert_eq!(state.spots.version(), 0);
        assert!(state.badge_cache.is_empty());
        assert!(!state.connected);
        assert!(!state.connecting);
        assert_eq!(state.status_text, "");
        assert!(!state.show_filter_sidebar);
        assert_eq!(state.search_query, "");
        assert_eq!(state.filter_band_selection, "ALL");
        assert_eq!(state.filter_mode_selection, "ALL");
        assert_eq!(state.filter_status, "ALL");
        assert_eq!(state.filter_source, "ALL");
        assert!(!state.filter_pota_sota_only);
        assert!(!state.show_add_cluster_dialog);
        assert_eq!(state.new_cluster_port, 7300);
        assert!(state.event_rx.is_none());
        assert!(state.stop_tx.is_none());
        assert!(state.cmd_tx.is_none());
    }
}
