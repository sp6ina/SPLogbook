// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okna robocze: operator trzyma je otwarte w trakcie łączności (`v1.6.0` 7A).
//!
//! Nie blokują przycisków nadawania ani formularza. Skróty z klawiatury blokuje tylko okno,
//! które jest właśnie w użyciu: ostatnio otwarte, kliknięte albo z polem, w którym stoi kursor.
//! `Esc` zamyka wtedy to okno. Pytania i ustawienia są w [`SpLogApp::any_modal_open`].

use crate::gui::app::SpLogApp;
use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkWindow {
    SpotAlerts,
    Calendar,
    DataSources,
    AntennaCompare,
    TxStatus,
    ConfirmGaps,
    ClubLogCards,
    LogCompare,
    ConfirmResult,
    AdifImport,
}

impl WorkWindow {
    const ALL: [Self; 10] = [
        Self::SpotAlerts,
        Self::Calendar,
        Self::DataSources,
        Self::AntennaCompare,
        Self::TxStatus,
        Self::ConfirmGaps,
        Self::ClubLogCards,
        Self::LogCompare,
        Self::ConfirmResult,
        Self::AdifImport,
    ];

    /// Identyfikator okna w egui.
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::SpotAlerts => "spot_alerts_window",
            Self::Calendar => "calendar_window",
            Self::DataSources => "data_sources_window",
            Self::AntennaCompare => "antenna_compare_window",
            Self::TxStatus => "tx_status_window",
            Self::ConfirmGaps => "confirm_gaps",
            Self::ClubLogCards => "clublog_cards",
            Self::LogCompare => "log_compare",
            Self::ConfirmResult => "confirm_result",
            Self::AdifImport => "adif_import_window",
        }
    }

    fn is_open(self, app: &SpLogApp) -> bool {
        match self {
            Self::SpotAlerts => app.cluster.alerts.window.open,
            Self::Calendar => app.calendar.open,
            Self::DataSources => app.feeds.window,
            Self::AntennaCompare => app.hearing.compare.window,
            Self::TxStatus => app.cat.tx_window.is_open(),
            Self::ConfirmGaps => app.online.services.gaps.is_some(),
            Self::ClubLogCards => app.online.clublog.cards.is_some(),
            Self::LogCompare => app.online.confirm.comparison.is_some(),
            Self::ConfirmResult => app.online.confirm.result.is_some(),
            Self::AdifImport => {
                let import = &app.runtime.adif_import;
                import.is_running() || import.interrupted.is_some()
            }
        }
    }

    /// Zamyka okno tak jak jego przycisk. Trwającego importu `Esc` nie przerywa.
    pub(crate) fn close(self, app: &mut SpLogApp) {
        match self {
            Self::SpotAlerts => {
                app.cluster.alerts.window.open = false;
                app.cluster.alerts.window.proposed = None;
            }
            Self::Calendar => app.calendar.open = false,
            Self::DataSources => app.feeds.window = false,
            Self::AntennaCompare => app.hearing.compare.window = false,
            Self::TxStatus => app.cat.tx_window.close(),
            Self::ConfirmGaps => app.online.services.gaps = None,
            Self::ClubLogCards => app.online.clublog.cards = None,
            Self::LogCompare => app.online.confirm.comparison = None,
            Self::ConfirmResult => app.online.confirm.result = None,
            Self::AdifImport => app.forget_interrupted_import(),
        }
    }
}

/// Które okno operator ma teraz pod ręką.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WindowInUse {
    /// Warstwa ostatnio otwarta, kliknięta albo z polem, które dostało fokus.
    layer: Option<egui::Id>,
    focused: Option<egui::Id>,
    /// Okna robocze otwarte w poprzedniej klatce, w kolejności [`WorkWindow::ALL`].
    open: [bool; WorkWindow::ALL.len()],
    blocked: bool,
}

/// Listy rozwijane i podpowiedzi leżą nad oknem, do którego należą: nie zmieniają okna.
fn window_layer(layer: egui::LayerId) -> Option<egui::Id> {
    matches!(layer.order, egui::Order::Background | egui::Order::Middle).then_some(layer.id)
}

impl SpLogApp {
    /// Ustala na początku klatki, którego okna używa operator.
    pub(crate) fn follow_window_in_use(&mut self, ctx: &egui::Context) {
        let open = WorkWindow::ALL.map(|window| window.is_open(self));
        let blocked = self.any_modal_open();
        let state = &mut self.gui.windows.in_use;
        // Pytanie, które się pojawiło, leży nad oknem roboczym.
        if blocked && !state.blocked {
            state.layer = None;
        }
        state.blocked = blocked;
        for (at, window) in WorkWindow::ALL.into_iter().enumerate() {
            if open[at] && !state.open[at] {
                state.layer = Some(egui::Id::new(window.id()));
            }
        }
        state.open = open;
        let focused = ctx.memory(egui::Memory::focused);
        if focused != state.focused {
            state.focused = focused;
            let layer = focused.and_then(|id| ctx.read_response(id));
            if let Some(layer) = layer.and_then(|response| window_layer(response.layer_id)) {
                state.layer = Some(layer);
            }
        }
        let pressed = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if let Some(Some(pos)) = pressed {
            match ctx.layer_id_at(pos) {
                None => state.layer = None,
                Some(layer) => {
                    if let Some(layer) = window_layer(layer) {
                        state.layer = Some(layer);
                    }
                }
            }
        }
    }

    /// Okno robocze, którego operator używa.
    pub(crate) fn work_window_in_use(&self) -> Option<WorkWindow> {
        let layer = self.gui.windows.in_use.layer?;
        let mut windows = WorkWindow::ALL.into_iter();
        windows.find(|window| egui::Id::new(window.id()) == layer && window.is_open(self))
    }
}
