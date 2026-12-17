// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

/// Stan cyfrowego rejestratora i odtwarzacza głosu (Voice Keyer / DVK).
#[derive(Debug, Clone, Default)]
pub struct VoiceKeyerState {
    pub show_window: bool,
    pub active: Option<usize>,
    pub recording: Option<usize>,
    /// Jedyne zadanie nadawania komunikatu (`10B.1g`, `F-HIGH-07`).
    pub tx: std::sync::Arc<crate::media::voice_keyer::VoiceTxSlot>,
}

impl VoiceKeyerState {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = VoiceKeyerState::default();
        assert!(!state.show_window);
        assert_eq!(state.active, None);
        assert_eq!(state.recording, None);

        assert!(!state.tx.is_gated_active());
    }
}
