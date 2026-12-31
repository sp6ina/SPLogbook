// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Stan nadawania w oknie: wskaźnik TX, odliczanie i komunikaty watchdoga oraz skutek
//! `PTT OFF` (`v1.6.0` 5A).
//!
//! Moduł tylko czyta migawkę huba. O nadawaniu decyduje arbiter, a zatrzymuje je aktor sesji.

use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;

use crate::cat::config::CatStationConfig;
use crate::cat::hub::{RigHubError, RigHubSnapshot};
use crate::cat::routing::RigId;
use crate::cat::runtime::CatRuntimeError;
use crate::cat::service::{
    RigServiceError, RigServiceState, StateFreshness, TxWatchdogOutcome, TxWatchdogStop,
};
use crate::cat::tx_arbiter::{TxArbiterError, TxArbiterState};
use crate::cat::tx_stop::TxClaim;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::SpLogApp;
use crate::gui::state::ToastSeverity;
use crate::gui::state::runtime::NoticeSender;
use crate::gui::theme::{Palette, ThemeExt};
use eframe::egui;

/// Przez tyle ostatnich sekund pasek stanu odlicza czas do zadziałania watchdoga.
const COUNTDOWN: Duration = Duration::from_secs(30);

/// Czas `m:ss`, taki sam we wszystkich językach.
pub(crate) fn minutes_seconds(time: Duration) -> String {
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

/// Tyle okno czeka na wynik `PTT OFF`. Samo wysłanie nie zależy od tego czasu.
pub(crate) const TX_OFF_TIMEOUT: Duration = Duration::from_millis(3000);

/// Stan nadawania pokazywany operatorowi: pięć stanów, każdy nazwany słowami.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TxShown {
    /// Program nie nadaje i żadne radio nie zgłasza nadawania.
    Receive,
    /// ON w drodze, bez potwierdzenia.
    Keying(Option<RigId>),
    /// Radio nadaje: z programu albo samo, na przykład z mikrofonu.
    Transmit(Option<RigId>),
    /// OFF w drodze, bez potwierdzenia.
    Releasing(RigId),
    /// Program nie wie, czy radio odbiera.
    Unknown(Option<RigId>),
}

impl TxShown {
    /// Stan do pokazania. `pending`: ON czeka jeszcze na hub, więc migawka go nie zna.
    /// `telemetry_tx`: ostatnia telemetria aktywnego radia mówiła o nadawaniu.
    pub(crate) fn of(snapshot: &RigHubSnapshot, pending: bool, telemetry_tx: bool) -> Self {
        match &snapshot.tx_state {
            TxArbiterState::Requesting { rig_id, .. } => Self::Keying(Some(rig_id.clone())),
            TxArbiterState::Owned { rig_id, .. } => Self::Transmit(Some(rig_id.clone())),
            TxArbiterState::Releasing { rig_id, .. } => Self::Releasing(rig_id.clone()),
            TxArbiterState::Unknown { rig_id, .. } => Self::Unknown(rig_id.clone()),
            TxArbiterState::Idle => {
                let mut stale = None;
                for (rig_id, session) in &snapshot.rigs {
                    if !session.state.as_ref().is_some_and(|state| state.ptt) {
                        continue;
                    }
                    if session.lifecycle == RigServiceState::Ready
                        && session.freshness == StateFreshness::Fresh
                    {
                        return Self::Transmit(Some(rig_id.clone()));
                    }
                    // Radio zamilkło w trakcie nadawania: nikt nie wie, czy już odbiera.
                    stale.get_or_insert_with(|| rig_id.clone());
                }
                if let Some(rig_id) = stale {
                    Self::Unknown(Some(rig_id))
                } else if pending {
                    Self::Keying(None)
                } else if telemetry_tx {
                    Self::Transmit(None)
                } else {
                    Self::Receive
                }
            }
        }
    }

    fn rig(&self) -> Option<&RigId> {
        match self {
            Self::Receive => None,
            Self::Releasing(rig_id) => Some(rig_id),
            Self::Keying(rig_id) | Self::Transmit(rig_id) | Self::Unknown(rig_id) => {
                rig_id.as_ref()
            }
        }
    }

    fn color(&self, palette: &Palette) -> egui::Color32 {
        match self {
            Self::Receive => palette.text_muted,
            Self::Transmit(_) => palette.tx,
            Self::Keying(_) | Self::Releasing(_) => palette.warning,
            Self::Unknown(_) => palette.danger,
        }
    }

    /// Nazwa stanu; `receiving` to nazwa odbioru w miejscu, które pokazuje stan.
    fn words(&self, receiving: &str, lang: Language) -> String {
        match self {
            Self::Receive => receiving.to_string(),
            Self::Keying(_) => tr(key::TX_STATE_KEYING, lang).to_string(),
            Self::Transmit(_) => format!("{} · TX ON", tr(key::TX_STATE_TRANSMIT, lang)),
            Self::Releasing(_) => tr(key::TX_STATE_RELEASING, lang).to_string(),
            Self::Unknown(_) => tr(key::TX_STATE_UNKNOWN, lang).to_string(),
        }
    }
}

/// Mówi operatorowi, że radio nie potwierdziło nadawania albo odbioru po PTT z okna.
#[derive(Clone)]
pub(crate) struct TxOffNotices {
    notices: NoticeSender,
    /// Nazwy radii z konfiguracji.
    labels: BTreeMap<RigId, String>,
    /// JS8Call trzeba zatrzymać ręcznie, więc „STOP nadawania” nie może mówić o sukcesie.
    js8_by_hand: bool,
}

impl TxOffNotices {
    fn label(&self, rig_id: &RigId) -> String {
        self.labels
            .get(rig_id)
            .cloned()
            .unwrap_or_else(|| rig_id.to_string())
    }

    /// Komunikat o nieudanym OFF: odmowa arbitra albo brak potwierdzenia z radia.
    fn failure(&self, rig_id: &RigId, error: &CatRuntimeError) -> Msg {
        let refused = matches!(
            error,
            CatRuntimeError::Hub(
                RigHubError::RigNotFound(_)
                    | RigHubError::HubShuttingDown
                    | RigHubError::TxArbiter(
                        TxArbiterError::NotOwner { .. } | TxArbiterError::OwnerMismatch { .. }
                    )
            )
        );
        Msg::new(if refused {
            key::TX_OFF_REFUSED
        } else {
            key::TX_OFF_UNCONFIRMED
        })
        .arg("rig", self.label(rig_id))
    }

    /// Powód, dla którego ON z okna nie zaczęło nadawania. `None`: odwołał je operator.
    fn request_failure(
        &self,
        rig_id: &RigId,
        claim: TxClaim,
        error: &CatRuntimeError,
    ) -> Option<Msg> {
        let reason = match error {
            CatRuntimeError::Hub(RigHubError::CancelledByPttOff) => return None,
            _ if claim == TxClaim::Unconfirmed => key::TX_ON_UNCONFIRMED,
            CatRuntimeError::Hub(
                RigHubError::TxArbiter(TxArbiterError::ExternalTransmitActive { .. })
                | RigHubError::Service(RigServiceError::ExternalTransmitActive),
            ) => key::TX_ON_ALREADY_TRANSMITS,
            CatRuntimeError::Hub(RigHubError::Service(RigServiceError::NotReady(_))) => {
                key::TX_ON_NOT_READY
            }
            _ => key::TX_ON_REFUSED,
        };
        Some(Msg::new(reason).arg("rig", self.label(rig_id)))
    }

    /// Czeka w tle na wynik ON i pokazuje tylko niepowodzenie.
    pub(crate) fn watch_request(
        &self,
        rig_id: RigId,
        result: tokio::task::JoinHandle<(TxClaim, Result<(), CatRuntimeError>)>,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            if let Ok((claim, Err(error))) = result.await
                && let Some(message) = this.request_failure(&rig_id, claim, &error)
            {
                this.notices.send(ToastSeverity::Warning, message);
            }
        });
    }

    /// Czeka w tle na wynik OFF jednego radia i pokazuje tylko niepowodzenie.
    pub(crate) fn watch_release(
        &self,
        rig_id: RigId,
        result: tokio::task::JoinHandle<Result<(), CatRuntimeError>>,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            if let Ok(Err(error)) = result.await {
                this.notices
                    .send(ToastSeverity::Warning, this.failure(&rig_id, &error));
            }
        });
    }

    /// Czeka w tle na wynik „STOP nadawania” i mówi, które radia nie potwierdziły odbioru.
    pub(crate) fn watch_stop(
        &self,
        result: tokio::task::JoinHandle<Vec<(RigId, CatRuntimeError)>>,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let Ok(failed) = result.await else { return };
            if failed.is_empty() && !this.js8_by_hand {
                this.notices
                    .send(ToastSeverity::Success, Msg::new(key::TX_STOP_DONE));
            }
            for (rig_id, error) in &failed {
                this.notices
                    .send(ToastSeverity::Error, this.failure(rig_id, error));
            }
        });
    }

    /// Czeka w tle na los potwierdzenia operatora i mówi, czy zostało przyjęte.
    pub(crate) fn watch_confirmation(
        &self,
        rigs: Vec<RigId>,
        result: tokio::task::JoinHandle<Result<(), CatRuntimeError>>,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let Ok(result) = result.await else { return };
            let (severity, message) = match result {
                Ok(()) => (ToastSeverity::Success, key::TX_CONFIRM_DONE),
                Err(CatRuntimeError::Hub(RigHubError::TxArbiter(
                    TxArbiterError::ExternalTransmitActive { .. },
                ))) => (ToastSeverity::Error, key::TX_CONFIRM_REFUSED_TX),
                Err(CatRuntimeError::Hub(RigHubError::TxArbiter(
                    TxArbiterError::AlreadyRequesting { .. },
                ))) => (ToastSeverity::Warning, key::TX_CONFIRM_REFUSED_BUSY),
                Err(_) => (ToastSeverity::Warning, key::TX_CONFIRM_REFUSED_CHANGED),
            };
            let names: Vec<String> = rigs.iter().map(|rig_id| this.label(rig_id)).collect();
            this.notices
                .send(severity, Msg::new(message).arg("rig", names.join(", ")));
        });
    }
}

/// Najdłuższa nazwa radia na pasku stanu i w panelu VFO.
const MAX_RIG_NAME_CHARS: usize = 24;

/// Nazwa radia z konfiguracji, a bez niej jego identyfikator.
pub(crate) fn rig_label(station: Option<&CatStationConfig>, rig_id: &RigId) -> String {
    station
        .into_iter()
        .flat_map(|station| &station.rigs)
        .find(|rig| rig.id == *rig_id && !rig.display_name.trim().is_empty())
        .map_or_else(|| rig_id.to_string(), |rig| rig.display_name.clone())
}

impl SpLogApp {
    /// Kanał komunikatów o skutku OFF dla portu PTT.
    pub(crate) fn tx_off_notices(&self) -> TxOffNotices {
        TxOffNotices {
            notices: self.runtime.notice_sender(),
            labels: self
                .cat
                .runtime
                .snapshot()
                .rigs
                .into_keys()
                .map(|rig_id| (rig_id.clone(), self.rig_label(&rig_id)))
                .collect(),
            js8_by_hand: {
                let js8 = &self.digital.js8call_state;
                js8.connected && js8.version.is_none()
            },
        }
    }

    /// Stan nadawania do pokazania w tej klatce.
    pub(crate) fn tx_shown(&self) -> TxShown {
        // Licznik przed migawką: żądanie zakończone pomiędzy odczytami ma już w niej wynik.
        let pending = self.cat.runtime.tx_request_in_flight();
        TxShown::of(&self.cat.runtime.snapshot(), pending, self.cat.ptt_active)
    }

    /// Nazwa stanu i radia, którego dotyczy.
    pub(crate) fn tx_shown_text(&self, shown: &TxShown, receiving: &str) -> String {
        let words = shown.words(receiving, self.gui.appearance.language);
        match shown.rig() {
            Some(rig_id) => {
                let name = self.rig_label(rig_id);
                // Długa nazwa nie może wypchnąć przycisków PTT; całą podaje okno „Stan TX”.
                match name.char_indices().nth(MAX_RIG_NAME_CHARS) {
                    Some((end, _)) => format!("{words}: {}…", &name[..end]),
                    None => format!("{words}: {name}"),
                }
            }
            None => words,
        }
    }

    /// Wskaźnik nadawania: nazwa stanu i radia. „TX nieznany” jest przyciskiem, który otwiera
    /// okno stanu TX.
    pub(crate) fn tx_state_indicator(&mut self, ui: &mut egui::Ui, receiving: &str, size: f32) {
        let lang = self.gui.appearance.language;
        let shown = self.tx_shown();
        let rich = egui::RichText::new(self.tx_shown_text(&shown, receiving))
            .size(size)
            .strong()
            .color(shown.color(&ui.palette()));
        if matches!(shown, TxShown::Unknown(_)) {
            if ui
                .button(rich)
                .on_hover_text(tr(key::TX_STATE_UNKNOWN_HINT, lang))
                .clicked()
            {
                self.cat.tx_window.open();
            }
        } else {
            ui.label(rich).on_hover_text(tr(key::VFO_PTT_TOOLTIP, lang));
        }
    }

    /// Nazwa radia z konfiguracji, a bez niej jego identyfikator.
    pub(crate) fn rig_label(&self, rig_id: &RigId) -> String {
        rig_label(self.config.cat_station.as_ref(), rig_id)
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
            tx: crate::cat::tx_insight::TxInsight::default(),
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
