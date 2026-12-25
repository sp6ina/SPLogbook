// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Kto mnie słyszy” (`v1.6.0` #3, `3A`): zgłoszenia z PSK Reporter i ze skimmerów RBN.

#[path = "app_antenna_compare.rs"]
mod antenna_compare;
#[path = "app_calendar.rs"]
mod calendar;
#[path = "app_data_sources.rs"]
mod data_sources;
#[path = "app_psk_send.rs"]
mod sending;

#[cfg(test)]
pub(crate) use calendar::CALENDAR_BANDS;

use super::SpLogApp;
use crate::cloud::psk_reporter::{
    Activity, PSK_QUERY, PSK_QUERY_URL, PskQuery, QueryEvent, Wanted, query_call,
};
use crate::cluster::aggregator::{SpotSource, sanitize_spot};
use crate::cluster::rbn::{SKIMMER_SUFFIX, skimmer_base_call};
use crate::cluster::telnet::DxSpot;
use crate::core::feed::FeedStatus;
use crate::core::geo::{Coordinates, locator_to_coordinates};
use crate::core::hearing::{self, Heard, HeardSource};

/// Tak często nadawanie jest dopisywane; zadanie w tle nie budzi się w każdej klatce.
const ACTIVITY_STEP_SECS: u64 = 10;

impl SpLogApp {
    /// Faza zdarzeń w tle: nadawanie stacji, wyniki zapytań, stare zgłoszenia. Klatka tylko
    /// odbiera gotowe dane; pyta i czyta zadanie w tle.
    pub(crate) fn poll_hearing(&mut self) {
        let now = self.feeds.clock.now();
        if self.hearing.station != self.config.station.callsign {
            self.hearing
                .station
                .clone_from(&self.config.station.callsign);
            let mut set = std::mem::take(&mut self.hearing.set);
            set.retain(|heard| self.is_own_call(&heard.sender));
            self.hearing.set = set;
            let mut history = std::mem::take(&mut self.hearing.compare.history);
            history.retain(|heard| self.is_own_call(&heard.sender));
            self.hearing.compare.history = history;
            self.hearing.error = None;
        }
        if self.hearing.pruned != now.unix / 60 {
            self.hearing.pruned = now.unix / 60;
            self.hearing.set.prune(now.unix);
            self.hearing.compare.history.prune(now.unix);
        }
        let noted = self.hearing.activity.is_some_and(|activity| {
            now.mono.saturating_sub(activity.last).as_secs() < ACTIVITY_STEP_SECS
        });
        if !noted && self.is_transmitting() {
            self.hearing.activity = Some(Activity::heard(self.hearing.activity, now.mono));
        }

        let wanted_on = self.config.data_sources.psk_reception && self.feeds.is_online();
        if wanted_on != self.hearing.query.is_some() {
            self.hearing.query = None;
            self.hearing.error = None;
            if wanted_on && let Some(fetcher) = self.feeds.fetcher() {
                let (wanted, wake) = (self.wanted_reports(), self.repaint_waker());
                self.hearing.query = Some(PskQuery::spawn(fetcher, PSK_QUERY_URL, wanted, wake));
            }
        }
        let Some(query) = &self.hearing.query else {
            return;
        };
        query.set(&self.wanted_reports());
        let events: Vec<QueryEvent> = query.drain().collect();
        for event in events {
            self.accept_reports(event, now.unix);
        }
    }

    fn wanted_reports(&self) -> Wanted {
        Wanted {
            call: query_call(&self.config.station.callsign),
            activity: self.hearing.activity,
            checks: self.hearing.checks,
        }
    }

    pub(crate) fn accept_reports(&mut self, event: QueryEvent, now: i64) {
        match event {
            // Odpowiedź dla poprzedniego znaku stacji.
            QueryEvent::Reports { call, .. } if !self.is_own_call(&call) => {}
            QueryEvent::Reports { reports, .. } => {
                self.hearing.error = None;
                self.note_for_comparison(&reports, now);
                self.hearing.set.extend(reports, now);
            }
            QueryEvent::Failed(error) => self.hearing.error = Some(error),
        }
    }

    /// Zgłoszenie własnego znaku przez skimmer RBN, zanim agregator je scali. Własny skimmer
    /// operatora nie mówi, że ktoś go słyszy.
    pub(crate) fn note_skimmer_report(&mut self, spot: &DxSpot) {
        if spot.origin.source != SpotSource::Rbn {
            return;
        }
        self.hearing.last_skimmer = Some(self.feeds.clock.now().unix);
        if !self.is_own_call(spot.dx_call.trim()) {
            return;
        }
        let mut spot = spot.clone();
        sanitize_spot(&mut spot);
        let skimmer = spot.spotter.trim().to_ascii_uppercase();
        let receiver = skimmer.strip_suffix(SKIMMER_SUFFIX).unwrap_or(&skimmer);
        if self.is_own_call(skimmer_base_call(receiver)) {
            return;
        }
        let rbn = spot.rbn.as_deref();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let heard = Heard {
            receiver: receiver.to_string(),
            locator: None,
            sender: spot.dx_call.trim().to_ascii_uppercase(),
            frequency_hz: (spot.frequency_khz * 1000.0).round() as u64,
            at: spot.received_at,
            mode: rbn.and_then(|rbn| rbn.mode).unwrap_or_default().to_string(),
            snr_db: rbn.and_then(|rbn| rbn.snr_db),
            source: HeardSource::Rbn,
        };
        let now = self.feeds.clock.now().unix;
        self.note_for_comparison(std::slice::from_ref(&heard), now);
        self.hearing.set.extend([heard], now);
    }

    /// Kiedy PSK Reporter był czytany i za ile wolno pytać znowu.
    pub(crate) fn psk_query_status(&self) -> FeedStatus {
        let now = self.feeds.clock.now();
        self.feeds.gate.status(&PSK_QUERY, 0, now)
    }

    /// Wiersze po zmianie zgłoszeń, lokatora albo bazy prefiksów, a wybór, kolejność, kierunki
    /// i znaki na mapę także po zmianie filtrów i co minutę (okno czasu się przesuwa).
    pub(crate) fn refresh_hearing_rows(&mut self) {
        let now = self.feeds.clock.now().unix;
        let prefixes = &self.services.prefix_matcher;
        let grid = &self.config.station.gridsquare;
        let state = &mut self.hearing;
        let current = state.rows_key.as_ref().is_some_and(|(set, place, rules)| {
            *set == state.set.version() && place == grid && *rules == prefixes.rules_version()
        });
        if !current {
            let key = (state.set.version(), grid.clone(), prefixes.rules_version());
            let country = |receiver: &str| match prefixes.lookup(skimmer_base_call(receiver)) {
                Some(found) => {
                    let centre = Coordinates::new(found.latitude, found.longitude);
                    (found.country, Some(centre))
                }
                None => (String::new(), None),
            };
            let station = locator_to_coordinates(grid).ok();
            state.rows = hearing::rows(&state.set, station, country);
            let bands = hearing::summary(&state.rows);
            state.band_names = bands.iter().map(|band| band.band).collect();
            let mut modes: Vec<String> = Vec::new();
            for row in &state.rows {
                if !row.heard.mode.is_empty() && !modes.contains(&row.heard.mode) {
                    modes.push(row.heard.mode.clone());
                }
            }
            modes.sort_unstable();
            state.modes = modes;
            state.rows_key = Some(key);
            state.picked_for = None;
        }
        let minute = now.div_euclid(60);
        let picked_for = state.picked_for.as_ref();
        if picked_for.is_none_or(|(view, at)| *view != state.view || *at != minute) {
            let since = now - state.view.window.secs();
            let recent = state.rows.iter().filter(|row| row.heard.at >= since);
            state.bands = hearing::summary(recent);
            state.picked = state.view.select(&state.rows, now);
            let picked = state.picked.iter().map(|&i| &state.rows[i]);
            state.directions = hearing::map::directions(picked);
            (state.marks, state.lost) = hearing::map::marks(&state.rows, &state.picked);
            state.picked_for = Some((state.view.clone(), minute));
            state.version += 1;
        }
    }
}
