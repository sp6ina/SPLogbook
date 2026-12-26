// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Stan nadawania w oknie: odliczanie i komunikaty watchdoga TX (`v1.6.0` 5A).
//!
//! Moduł tylko czyta migawkę huba. O nadawaniu decyduje arbiter, a zatrzymuje je aktor sesji.

use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;

use crate::cat::hub::RigHubSnapshot;
use crate::cat::routing::RigId;
use crate::cat::service::{TxWatchdogOutcome, TxWatchdogStop};
use crate::cat::tx_arbiter::TxArbiterState;
use crate::core::i18n::{Msg, key};
use crate::gui::SpLogApp;
use crate::gui::state::ToastSeverity;
use eframe::egui;

/// Przez tyle ostatnich sekund pasek stanu odlicza czas do zadziałania watchdoga.
const COUNTDOWN: Duration = Duration::from_secs(30);

/// Czas `m:ss`, taki sam we wszystkich językach.
fn minutes_seconds(time: Duration) -> String {
    let secs = time.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Ile zostało do przerwania nadawania, które prowadzi program.
fn watchdog_remaining(snapshot: &RigHubSnapshot, now: Instant) -> Option<Duration> {
    let (TxArbiterState::Owned { rig_id, .. } | TxArbiterState::Requesting { rig_id, .. }) =
        &snapshot.tx_state
    else {
        return None;
    };
    let at = snapshot.rigs.get(rig_id)?.tx_watchdog_at?;
    Some(at.saturating_duration_since(now))
}

/// Odliczanie do pokazania teraz: pełne sekundy, zaokrąglone w górę.
fn countdown_secs(remaining: Duration) -> Option<u64> {
    (remaining <= COUNTDOWN).then(|| remaining.as_millis().div_ceil(1000) as u64)
}

/// Zatrzymania przez watchdoga, o których operator już wie.
#[derive(Debug, Default)]
pub struct WatchdogNotices(BTreeMap<RigId, Instant>);

impl WatchdogNotices {
    /// Nowe, rozstrzygnięte zatrzymania; każde dokładnie raz.
    fn take_new(&mut self, snapshot: &RigHubSnapshot) -> Vec<(RigId, TxWatchdogStop)> {
        let mut new = Vec::new();
        for (rig_id, session) in &snapshot.rigs {
            let Some(stop) = session.tx_watchdog_stop else {
                continue;
            };
            if stop.outcome != TxWatchdogOutcome::Pending
                && self.0.insert(rig_id.clone(), stop.at) != Some(stop.at)
            {
                new.push((rig_id.clone(), stop));
            }
        }
        new
    }
}

impl SpLogApp {
    /// Nazwa radia z konfiguracji, a bez niej jego identyfikator.
    pub(crate) fn rig_label(&self, rig_id: &RigId) -> String {
        self.config
            .cat_station
            .iter()
            .flat_map(|station| &station.rigs)
            .find(|rig| rig.id == *rig_id && !rig.display_name.trim().is_empty())
            .map_or_else(|| rig_id.to_string(), |rig| rig.display_name.clone())
    }

    /// Mówi operatorowi, że watchdog przerwał nadawanie: które radio, po jakim czasie i czy
    /// radio potwierdziło odbiór.
    pub(crate) fn notice_tx_watchdog(&mut self, snapshot: &RigHubSnapshot) {
        for (rig_id, stop) in self.cat.watchdog_notices.take_new(snapshot) {
            let (severity, message) = match stop.outcome {
                TxWatchdogOutcome::ReceiveConfirmed(_) => {
                    (ToastSeverity::Warning, key::TX_WATCHDOG_STOPPED)
                }
                _ => (ToastSeverity::Error, key::TX_WATCHDOG_UNCONFIRMED),
            };
            let text = Msg::new(message)
                .arg("rig", self.rig_label(&rig_id))
                .arg("time", minutes_seconds(stop.limit))
                .text(self.gui.appearance.language);
            self.gui.chrome.push_status_toast(severity, text);
        }
    }

    /// Tekst odliczania watchdoga dla paska stanu; `None` poza ostatnimi 30 sekundami.
    pub(crate) fn tx_watchdog_countdown(&self, ctx: &egui::Context) -> Option<String> {
        let remaining = watchdog_remaining(&self.cat.runtime.snapshot(), Instant::now())?;
        // Pasek ma się odświeżać sam, także gdy nic innego się nie dzieje.
        let refresh = remaining.checked_sub(COUNTDOWN).unwrap_or_default();
        ctx.request_repaint_after(refresh.max(Duration::from_millis(250)));
        let secs = countdown_secs(remaining)?;
        Some(
            Msg::new(key::TX_WATCHDOG_COUNTDOWN)
                .arg("secs", secs)
                .text(self.gui.appearance.language),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::rig::RigCapabilities;
    use crate::cat::routing::RigCommandId;
    use crate::cat::service::RigServiceSnapshot;

    fn snapshot(tx_state: TxArbiterState, session: RigServiceSnapshot) -> RigHubSnapshot {
        RigHubSnapshot {
            rigs: BTreeMap::from([(session.rig_id.clone(), session)]),
            active_rx: None,
            active_tx: None,
            tx_state,
            shutting_down: false,
        }
    }

    #[test]
    fn v160_countdown_covers_the_last_thirty_seconds_of_own_transmission() {
        let now = Instant::now();
        let rig_id = RigId::new("rig-1").unwrap();
        let mut session = RigServiceSnapshot::initial(rig_id.clone(), RigCapabilities::all());
        session.tx_watchdog_at = Some(now + Duration::from_secs(31));
        let owned = TxArbiterState::Owned {
            rig_id,
            command_id: RigCommandId::new(1),
        };
        let shown = |state: &TxArbiterState, session: &RigServiceSnapshot, now| {
            watchdog_remaining(&snapshot(state.clone(), session.clone()), now)
                .and_then(countdown_secs)
        };
        assert_eq!(shown(&owned, &session, now), None);
        assert_eq!(
            shown(&owned, &session, now + Duration::from_secs(1)),
            Some(30)
        );
        assert_eq!(
            shown(&owned, &session, now + Duration::from_secs(30)),
            Some(1)
        );
        assert_eq!(
            shown(&owned, &session, now + Duration::from_secs(40)),
            Some(0)
        );
        // Po zakończeniu nadawania i bez czuwania nie ma czego odliczać.
        let later = now + Duration::from_secs(10);
        assert_eq!(shown(&TxArbiterState::Idle, &session, later), None);
        session.tx_watchdog_at = None;
        assert_eq!(shown(&owned, &session, later), None);
    }

    #[test]
    fn v160_every_watchdog_stop_is_told_once_and_only_when_it_is_settled() {
        let now = Instant::now();
        let mut session =
            RigServiceSnapshot::initial(RigId::new("rig-1").unwrap(), RigCapabilities::all());
        let mut notices = WatchdogNotices::default();
        let mut new = |session: &RigServiceSnapshot| {
            notices
                .take_new(&snapshot(TxArbiterState::Idle, session.clone()))
                .len()
        };
        assert_eq!(new(&session), 0);
        let mut stop = TxWatchdogStop {
            at: now,
            limit: Duration::from_secs(180),
            attempts: 1,
            outcome: TxWatchdogOutcome::Pending,
        };
        session.tx_watchdog_stop = Some(stop);
        assert_eq!(new(&session), 0);
        stop.outcome = TxWatchdogOutcome::Exhausted;
        session.tx_watchdog_stop = Some(stop);
        assert_eq!(new(&session), 1);
        assert_eq!(new(&session), 0);
        stop.at = now + Duration::from_secs(1);
        session.tx_watchdog_stop = Some(stop);
        assert_eq!(new(&session), 1);
    }

    #[test]
    fn v160_watchdog_time_reads_the_same_in_every_language() {
        assert_eq!(minutes_seconds(Duration::from_secs(30)), "0:30");
        assert_eq!(minutes_seconds(Duration::from_secs(180)), "3:00");
        assert_eq!(minutes_seconds(Duration::from_secs(605)), "10:05");
    }
}
