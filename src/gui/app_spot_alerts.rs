// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Alerty spotów (`v1.6.0` #1, `1D`). Alert korzysta z tej samej oceny co odznaka spotu
//! ([`SpLogApp::spot_rating`]), więc nie mogą się różnić.

use super::SpLogApp;
use crate::cluster::telnet::DxSpot;
use crate::core::i18n::{Msg, key};
use crate::core::spot_need::SpotNeed;
use crate::gui::state::ToastSeverity;
use crate::gui::state::spot_alerts::AwaitingSpot;
use crate::media::sounds::{self, Chime};
use std::collections::HashSet;

/// Starszy spot nie alarmuje.
const MAX_ALERT_AGE_SECS: i64 = 10 * 60;

impl SpLogApp {
    /// Alert nowego spotu. Bez wczytanego dziennika nic nie jest „nowe”: spot czeka na niego.
    pub(crate) fn alert_on_spot(&mut self, spot: &DxSpot) {
        if !self.config.notifications.spot_alerts {
            return;
        }
        let journal = &self.active_journal.id;
        if self.cluster.needed.snapshot(journal).is_none() {
            let awaiting = &mut self.cluster.alerts.awaiting;
            if awaiting.len() >= AwaitingSpot::LIMIT {
                awaiting.pop_front();
            }
            awaiting.push_back(AwaitingSpot::of(spot));
            return;
        }
        if self.spot_rating(spot).assessment.need != SpotNeed::Atno {
            return;
        }
        sounds::play(Chime::NewDxcc);
        self.gui.chrome.push_status_toast(
            ToastSeverity::Info,
            Msg::new(key::CLUSTER_ATNO_ALERT)
                .arg("call", &spot.dx_call)
                .arg("band", &spot.band)
                .arg("freq", format!("{:.1}", spot.frequency_khz))
                .text(self.gui.appearance.language),
        );
    }

    /// Ocenia spoty, które czekały na dziennik: te, które są nadal na liście i świeże.
    pub(crate) fn alert_on_awaiting_spots(&mut self, now: i64) {
        let journal = &self.active_journal.id;
        if self.cluster.alerts.awaiting.is_empty()
            || self.cluster.needed.snapshot(journal).is_none()
        {
            return;
        }
        let awaiting: HashSet<AwaitingSpot> = self.cluster.alerts.awaiting.drain(..).collect();
        // Lista jest od najnowszego, a alerty idą w kolejności zgłoszeń.
        let spots: Vec<DxSpot> = self
            .cluster
            .spots
            .iter()
            .rev()
            .filter(|spot| now - spot.received_at <= MAX_ALERT_AGE_SECS)
            .filter(|spot| awaiting.contains(&AwaitingSpot::of(spot)))
            .cloned()
            .collect();
        for spot in &spots {
            self.alert_on_spot(spot);
        }
    }
}
