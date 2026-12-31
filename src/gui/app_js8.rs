// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! JS8Call w aplikacji (`v1.6.0` #4, `4A`): wiadomości, stacje i polecenia operatora. Wiadomość
//! i heartbeat wychodzą tylko z kliknięcia w oknie JS8Call, po jednym poleceniu na kliknięcie.

use super::app_station_tx::DigitalProgram;
use super::*;
use crate::cluster::aggregator::{SpotOrigin, SpotSource};
use crate::cluster::telnet::DxSpot;
use crate::core::geo::{
    Coordinates, calculate_bearing_deg, calculate_distance_km, locator_to_coordinates,
};
use crate::core::i18n::Key;
use crate::digital::js8_action::{Js8Action, Outcome};
use crate::digital::js8_inbox::{Audience, Heard, audience};
use crate::digital::js8_link::{Js8Event, js8_link};
use crate::digital::js8_protocol::{self, Js8Command};
use crate::gui::state::callers::Place;
use crate::gui::state::js8::{FactsBasis, Js8Facts};
use crate::gui::state::{Tile, ToastSeverity};
use crate::media::sounds::{self, Chime};
use std::time::Instant;

/// Najwięcej zdarzeń obsłużonych w jednej klatce; reszta czeka na następną.
const EVENTS_PER_FRAME: usize = 200;

impl SpLogApp {
    /// Nowe zdarzenia z JS8Call i upływ czasu ostatniego polecenia.
    pub fn poll_js8_window(&mut self, instant: Instant) {
        let state = &mut self.digital.js8;
        let events: Vec<Js8Event> = state
            .remote
            .iter()
            .flat_map(|remote| remote.events.try_iter().take(EVENTS_PER_FRAME))
            .collect();
        let now = self.feeds.clock.now().unix;
        for event in events {
            self.js8_event(event, now, instant);
        }
        let action = self.digital.js8.action.as_mut();
        if action.is_some_and(|action| action.tick(instant)) {
            self.order_js8(Js8Command::ReadText);
        }
        self.warn_js8_still_transmits();
        let shown = self.views.panel(Tile::Js8Call).visible;
        if shown {
            self.refresh_js8_facts();
        }
    }

    pub(crate) fn js8_event(&mut self, event: Js8Event, now: i64, instant: Instant) {
        let state = &mut self.digital.js8;
        if let Some(action) = &mut state.action {
            action.observe(&event, instant);
        }
        match event {
            Js8Event::Heard(heard) => {
                self.spot_js8_station(&heard, now);
                self.digital.js8.inbox.hear(heard);
            }
            Js8Event::Directed(message) => {
                let groups = state.config.iter().flat_map(|config| &config.groups);
                let groups: Vec<String> = groups.chain(&self.config.js8.groups).cloned().collect();
                let own = &self.config.station.callsign;
                let calls = [self.digital.js8call_state.callsign.as_str(), own.as_str()];
                let audience = audience(&message.to, &calls, &groups);
                if audience == Audience::Me && self.config.js8.alert {
                    let text = Msg::new(key::JS8_MESSAGE_ARRIVED).arg("call", &message.from);
                    let text = text.text(self.gui.appearance.language);
                    let chrome = &mut self.gui.chrome;
                    chrome.push_status_toast(ToastSeverity::Info, text);
                    sounds::play(Chime::NewIota);
                }
                self.digital.js8.inbox.add(message, audience);
            }
            Js8Event::Config(config) => state.config = Some(config),
            Js8Event::Transmits(on) => state.transmits = Some(on),
            Js8Event::Info(text) => state.info = text,
            Js8Event::Status(text) => state.status = text,
            Js8Event::Connected | Js8Event::Disconnected => state.forget_program(),
            Js8Event::Box(_) | Js8Event::Delivery(..) => {}
        }
    }

    /// Spot stacji słyszanej przez JS8Call, jeśli operator włączył to w ustawieniach: zgłoszenie
    /// automatyczne, z częstotliwością z wiadomości.
    fn spot_js8_station(&mut self, heard: &Heard, now: i64) {
        if !self.config.js8.spots || heard.freq_hz == 0 || self.is_own_call(&heard.call) {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let frequency_khz = heard.freq_hz as f64 / 1000.0;
        let snr = heard.snr.map(|snr| format!(" {snr:+} dB"));
        let grid = heard.grid.as_ref().map(|grid| format!(" {grid}"));
        let time = jiff::Timestamp::from_second(now).unwrap_or_default();
        let spot = DxSpot {
            spotter: "JS8Call".to_string(),
            frequency_khz,
            dx_call: heard.call.clone(),
            comment: format!("JS8{}{}", snr.unwrap_or_default(), grid.unwrap_or_default()),
            time_utc: time.strftime("%H%M").to_string(),
            band: crate::cluster::telnet::band_for_freq_khz(frequency_khz),
            is_ft8: false,
            is_skimmer: true,
            received_at: now,
            coords: None,
            awards: crate::cluster::spot_awards::SpotAwards::default(),
            origin: SpotOrigin::new(SpotSource::Js8Call),
            rbn: None,
        };
        let report = self.spot_report(&spot);
        if self.ingest_spot(spot).is_accepted() {
            self.alert_on_report(report, now);
        }
    }

    /// Dane stacji z listy, liczone od nowa tylko po zmianie.
    fn refresh_js8_facts(&mut self) {
        let station = &self.config.station;
        let basis: FactsBasis = (
            self.digital.js8.inbox.version(),
            self.cluster.badge_epoch,
            station.callsign.clone(),
            station.gridsquare.clone(),
        );
        if self.digital.js8.basis.as_ref() == Some(&basis) {
            return;
        }
        let here = locator_to_coordinates(&station.gridsquare).ok();
        self.digital.js8.basis = Some(basis);
        let heard = self.digital.js8.inbox.stations().to_vec();
        let mut facts = std::collections::HashMap::new();
        for heard in heard {
            #[allow(clippy::cast_precision_loss)]
            let band = crate::cluster::telnet::band_for_freq_khz(heard.freq_hz as f64 / 1000.0);
            let rating = self.station_rating(&heard.call, &band, Some("JS8"));
            let country = self.services.prefix_matcher.lookup(&heard.call);
            let exact = heard.grid.as_deref();
            let exact = exact.and_then(|grid| locator_to_coordinates(grid).ok());
            let there = exact.or_else(|| {
                let country = country.as_ref()?;
                Some(Coordinates::new(country.latitude, country.longitude))
            });
            let place = here.zip(there).map(|(here, there)| Place {
                km: calculate_distance_km(here, there),
                azimuth: calculate_bearing_deg(here, there),
                exact: exact.is_some(),
            });
            let known = Js8Facts {
                band,
                rating,
                country: country.map(|country| country.country),
                place: place.filter(|place| place.km.is_finite()),
            };
            facts.insert(heard.call, known);
        }
        self.digital.js8.facts = facts;
    }

    /// Jedno polecenie do JS8Call; numer polecenia albo `None`, gdy przepadło.
    fn order_js8(&mut self, command: Js8Command) -> Option<u64> {
        let state = &mut self.digital.js8;
        state.next_number += 1;
        let number = state.next_number;
        let remote = state.remote.as_ref();
        remote
            .is_some_and(|remote| remote.order(number, command))
            .then_some(number)
    }

    /// Działanie operatora: polecenie i jego los.
    fn act_js8(&mut self, command: Js8Command) {
        let number = self.order_js8(command.clone());
        let mut action = Js8Action::new(number.unwrap_or_default(), command);
        if number.is_none() {
            action.outcome = Outcome::NotSent;
        }
        self.digital.js8.action = Some(action);
    }

    /// „Wstaw do JS8Call”: wypełnia pole, nadaje operator w JS8Call.
    pub(crate) fn fill_js8(&mut self, text: String) {
        self.act_js8(Js8Command::SetText(text));
    }

    /// Dlaczego wiadomość albo heartbeat nie może teraz wyjść.
    pub(crate) fn js8_refusal(&self) -> Option<String> {
        let lang = self.gui.appearance.language;
        let reason = |key: Key| Some(tr(key, lang).to_string());
        if !self.config.js8.send {
            return reason(key::JS8_SEND_OFF);
        }
        if !self.digital.js8call_state.connected {
            return reason(key::JS8_NOT_CONNECTED);
        }
        if self.digital.js8.transmits == Some(true) {
            return reason(key::JS8_TRANSMITS);
        }
        self.digital_tx_refusal(&DigitalProgram::Js8Call)
    }

    /// „Wyślij”: jedno kliknięcie to jedna wiadomość.
    pub(crate) fn send_js8(&mut self, text: String) {
        if let Some(reason) = self.js8_refusal() {
            self.refuse_js8(&reason);
            return;
        }
        self.act_js8(js8_protocol::order_message(text));
    }

    /// Jeden heartbeat; tylko gdy ta wersja JS8Call go obsługuje.
    pub(crate) fn heartbeat_js8(&mut self) {
        let lang = self.gui.appearance.language;
        let reason = self.js8_refusal().or_else(|| {
            let possible = self.js8_heartbeat_supported();
            (!possible).then(|| tr(key::JS8_NO_HEARTBEAT, lang).to_string())
        });
        if let Some(reason) = reason {
            self.refuse_js8(&reason);
            return;
        }
        self.act_js8(js8_protocol::order_heartbeat());
    }

    pub(crate) fn js8_heartbeat_supported(&self) -> bool {
        let config = self.digital.js8.config.as_ref();
        config.is_some_and(|config| config.can_heartbeat == Some(true))
    }

    /// „Zatrzymaj nadawanie”: zawsze dozwolone. Starsza wersja nie zna polecenia.
    pub(crate) fn halt_js8(&mut self) {
        if self.digital.js8call_state.version.is_some() {
            self.act_js8(Js8Command::Halt);
        } else {
            let text = tr(key::JS8_HALT_BY_HAND, self.gui.appearance.language);
            self.refuse_js8(text);
        }
    }

    /// Zatrzymanie, które się nie udało, musi być widać także bez okna JS8Call.
    fn warn_js8_still_transmits(&mut self) {
        let Some(action) = &self.digital.js8.action else {
            return;
        };
        let failed = action.command == Js8Command::Halt && action.outcome.is_problem();
        if !failed || self.digital.js8.halt_reported == Some(action.number) {
            return;
        }
        self.digital.js8.halt_reported = Some(action.number);
        let text = crate::gui::js8_panel::outcome_text(
            &action.command,
            &action.outcome,
            self.gui.appearance.language,
        );
        self.refuse_js8(&text);
    }

    fn refuse_js8(&mut self, reason: &str) {
        let chrome = &mut self.gui.chrome;
        chrome.push_status_toast(ToastSeverity::Warning, reason.to_string());
    }

    /// Droga poleceń dla nowego nasłuchu JS8Call.
    pub(crate) fn new_js8_link(&mut self) -> crate::digital::js8_link::Js8Link {
        let (remote, link) = js8_link();
        self.digital.js8.disconnect();
        self.digital.js8.remote = Some(remote);
        link
    }
}
