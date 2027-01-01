// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Application chrome state (status bar, toast notifications, palette, wizard, manual).

use super::toast::{ToastQueue, ToastSeverity};

/// State for top/bottom chrome, toasts, manual, wizard, and command palette.
#[derive(Default)]
pub struct ChromeState {
    pub status_message: Option<String>,
    /// Kolejka powiadomień z ważnością (zastępuje pojedynczy slot).
    pub toasts: ToastQueue,
    /// W tej klatce operator pisze w polu z danymi stacji.
    pub typing_station: bool,
    pub show_welcome_wizard: bool,
    pub wizard_tab: u8,
    /// Ustawienia sprzed otwarcia kreatora, do których wraca „Anuluj”.
    pub wizard_before: Option<Box<crate::gui::welcome_wizard::WizardBefore>>,
    /// Pasek o brakujących plikach krajów ukryty do końca sesji.
    pub reference_banner_dismissed: bool,
    pub show_about_window: bool,
    pub show_shortcuts_window: bool,
    pub show_legend_window: bool,
    pub show_command_palette: bool,
    pub command_palette_query: String,
    pub command_palette_selected: usize,
    /// Pole wyszukiwania palety dostaje fokus w pierwszej klatce po otwarciu (F-02).
    pub command_palette_focus_pending: bool,
    pub show_user_manual: bool,
    pub manual_section: Option<String>,
    pub manual_selected: usize,
    /// Raporty awarii z poprzednich sesji (D-36).
    pub crash_reports: crate::gui::app::app_crash::CrashReportsUi,
}

impl ChromeState {
    /// Dodaje powiadomienie o zadanej ważności do kolejki.
    pub fn push_status_toast(&mut self, severity: ToastSeverity, message: impl Into<String>) {
        self.toasts.push(severity, message);
    }

    /// Otwiera paletę poleceń z pustym zapytaniem; pole wyszukiwania dostaje fokus w pierwszej
    /// klatce, więc można od razu pisać, wybrać strzałkami i zatwierdzić Enterem (F-02).
    pub fn open_command_palette(&mut self) {
        self.show_command_palette = true;
        self.command_palette_query.clear();
        self.command_palette_selected = 0;
        self.command_palette_focus_pending = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = ChromeState::default();
        assert!(state.status_message.is_none());
        assert!(state.toasts.is_empty());
        assert!(!state.show_welcome_wizard);
        assert_eq!(state.wizard_tab, 0);
        assert!(!state.reference_banner_dismissed);
        assert!(!state.show_about_window);
        assert!(!state.show_shortcuts_window);
        assert!(!state.show_legend_window);
        assert!(!state.show_command_palette);
        assert_eq!(state.command_palette_query, "");
        assert_eq!(state.command_palette_selected, 0);
        assert!(!state.command_palette_focus_pending);
        assert!(!state.show_user_manual);
        assert!(state.manual_section.is_none());
        assert_eq!(state.manual_selected, 0);
    }
}
