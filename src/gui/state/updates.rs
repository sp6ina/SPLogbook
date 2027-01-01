//! Application update state.

/// Wynik instalacji aktualizacji przekazany z zadania w tle do GUI (M-08).
///
/// O zamknięciu aplikacji decyduje jawne pole, a nie treść komunikatu (np. jego emoji).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInstallOutcome {
    /// Komunikat dla operatora.
    pub message: String,
    /// Czy aplikacja ma się teraz zamknąć, by pomocnik lub instalator dokończył aktualizację.
    pub close_application: bool,
}

/// State for update checks, changelog display, and binary installation.
#[derive(Default)]
pub struct UpdateState {
    pub show_update_window: bool,
    pub show_changelog_window: bool,
    pub update_check_status: Option<String>,
    pub update_check_rx:
        Option<std::sync::mpsc::Receiver<crate::cloud::updater::UpdateCheckOutcome>>,
    pub update_available: Option<crate::cloud::updater::LatestRelease>,
    pub update_install_status: Option<String>,
    pub update_install_rx: Option<std::sync::mpsc::Receiver<UpdateInstallOutcome>>,
    pub pending_restart: bool,
    /// Droga aktualizacji tej instalacji, wykrywana przy pierwszym otwarciu okna.
    pub delivery: Option<crate::cloud::updater::UpdateDelivery>,
}

impl UpdateState {
    /// Czy aktualizacja jest właśnie pobierana albo czeka na zamknięcie programu.
    #[must_use]
    pub fn is_installing(&self) -> bool {
        self.update_install_rx.is_some() || self.pending_restart
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = UpdateState::default();
        assert!(!state.show_update_window);
        assert!(!state.show_changelog_window);
        assert!(state.update_check_status.is_none());
        assert!(state.update_check_rx.is_none());
        assert!(state.update_available.is_none());
        assert!(state.update_install_status.is_none());
        assert!(state.update_install_rx.is_none());
        assert!(!state.pending_restart);
        assert!(state.delivery.is_none());
    }
}
