// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Window visibility and window-specific UI state.

/// Leniwe szczegóły dyplomu (`v1.5.0` #6, 2.4): `id` QSO komórki albo wiersza widoku, od
/// najnowszego; wiersze strony czyta pula RO po `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwardDetail {
    /// Dziennik, z którego pochodzą `id` (inny dziennik zamyka szczegóły).
    pub journal_id: String,
    pub title: String,
    pub ids: Vec<i64>,
    pub page: usize,
    /// Sponsor potwierdzeń w chwili otwarcia (`10B.1b`, `B-07`): polityka zakładki „Inne”
    /// (`DETAILS_SPONSORS`) albo przełącznik sponsora zakładek 7–11 — status w szczegółach
    /// zgadza się z wierszem tabeli, z którego je otwarto.
    pub sponsor: crate::core::awards::Sponsor,
}

/// Visibility flags and transient state for secondary and floating windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowState {
    pub show_bandmap_window: bool,
    /// Spoty klastra pogrupowane po paśmie dla pasków panoramy (przebudowa po zmianie listy).
    pub bandmap_spots: crate::gui::bandmap::BandSpotIndex,
    pub show_vfo_panel: bool,
    pub show_cluster_panel: bool,
    pub show_cat_settings_window: bool,
    pub show_workspace_profiles_window: bool,
    pub show_multi_op_window: bool,
    pub awards_matrix_tab: usize,
    pub awards_other_subtab: usize,
    pub awards_other_search: String,
    /// Polityka sponsora widoków 6B.2 (pozycja w `core::awards::views::SPONSORS`).
    pub awards_sponsor: usize,
    /// Rok CQ DX Marathon (`None` = najnowszy z QSO).
    pub awards_marathon_year: Option<i64>,
    /// Encja macierzy encja × pasmo × emisja (`None` = pierwsza).
    pub awards_matrix_entity: Option<String>,
    pub awards_detail: Option<AwardDetail>,
    pub show_quick_access_customizer: bool,
    pub show_status_bar_settings: bool,
    /// Otwarte okno personalizacji motywu z edytowanym kolorem.
    pub theme_accent_draft: Option<crate::gui::theme_customizer::AccentDraft>,
    pub show_column_settings: bool,
    pub column_preset_name: String,
    pub show_station_profiles_window: bool,
    /// Lista poleceń pola znaku.
    pub show_entry_commands: bool,
    /// Wybór widocznych pól formularza QSO.
    pub show_entry_fields: bool,
    /// Które okno robocze jest w użyciu.
    pub(crate) in_use: crate::gui::work_windows::WindowInUse,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            show_bandmap_window: false,
            bandmap_spots: crate::gui::bandmap::BandSpotIndex::default(),
            show_vfo_panel: true,
            show_cluster_panel: true,
            show_cat_settings_window: false,
            show_workspace_profiles_window: false,
            show_multi_op_window: false,
            awards_matrix_tab: 0,
            awards_other_subtab: 0,
            awards_other_search: String::new(),
            awards_sponsor: 3,
            awards_marathon_year: None,
            awards_matrix_entity: None,
            awards_detail: None,
            show_quick_access_customizer: false,
            show_status_bar_settings: false,
            theme_accent_draft: None,
            show_column_settings: false,
            column_preset_name: String::new(),
            show_station_profiles_window: false,
            show_entry_commands: false,
            show_entry_fields: false,
            in_use: crate::gui::work_windows::WindowInUse::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let ws = WindowState::default();
        assert!(!ws.show_bandmap_window);
        assert_eq!(
            ws.bandmap_spots,
            crate::gui::bandmap::BandSpotIndex::default()
        );
        assert!(ws.show_vfo_panel);
        assert!(ws.show_cluster_panel);
        assert!(!ws.show_cat_settings_window);
        assert!(!ws.show_workspace_profiles_window);
        assert!(!ws.show_multi_op_window);
        assert_eq!(ws.awards_matrix_tab, 0);
        assert_eq!(ws.awards_other_subtab, 0);
        assert_eq!(ws.awards_other_search, "");
        assert_eq!(ws.awards_sponsor, 3, "ARRL+CQ");
        assert_eq!(ws.awards_marathon_year, None);
        assert_eq!(ws.awards_matrix_entity, None);
        assert_eq!(ws.awards_detail, None);
        assert!(!ws.show_quick_access_customizer);
        assert!(!ws.show_column_settings);
        assert_eq!(ws.column_preset_name, "");
        assert!(!ws.show_station_profiles_window);
    }
}
