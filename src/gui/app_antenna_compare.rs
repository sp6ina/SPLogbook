// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Porównanie anten w programie: stan nadawania, historia zgłoszeń i `MY_ANTENNA`.

use super::SpLogApp;
use crate::cluster::rbn::skimmer_base_call;
use crate::core::antenna_compare::{Comparison, MAX_PAIR_MINUTES, compare, rbn_wait_secs};
use crate::core::geo::{Coordinates, calculate_bearing_deg, locator_to_coordinates};
use crate::core::hearing::Heard;
use crate::core::i18n::{Msg, key};
use crate::gui::state::ToastSeverity;

impl SpLogApp {
    /// Włącza albo wyłącza zbieranie zgłoszeń. Stan nadawania trzeba potem wybrać: program nie
    /// zgaduje, co jest podłączone.
    pub(crate) fn set_antenna_comparison(&mut self, enabled: bool) {
        let now = self.feeds.clock.now().unix;
        let state = &mut self.hearing.compare;
        state.enabled = enabled;
        state.timeline.switch(now, None);
    }

    /// Operator mówi, co jest teraz podłączone. Program niczego nie przełącza w radiu.
    pub(crate) fn choose_tx_state(&mut self, name: Option<String>) {
        let now = self.feeds.clock.now().unix;
        let state = &mut self.hearing.compare;
        if !state.enabled || state.timeline.current() == name.as_deref() {
            return;
        }
        if let Some(name) = &name
            && !state.pair.contains(&Some(name.clone()))
            && let Some(free) = state.pair.iter_mut().find(|slot| slot.is_none())
        {
            *free = Some(name.clone());
        }
        state.timeline.switch(now, name.clone());
        if let Some(name) = name {
            let lang = self.lang();
            let text = Msg::new(key::COMPARE_NOW_ON).arg("name", name).text(lang);
            (self.gui.chrome).push_status_toast(ToastSeverity::Info, text);
        }
    }

    /// Skrót i paleta: z A na B i z powrotem. Bez dwóch stanów otwiera okno z wyjaśnieniem.
    pub(crate) fn toggle_tx_state(&mut self) {
        let state = &self.hearing.compare;
        let [Some(a), Some(b)] = &state.pair else {
            return self.explain_tx_states();
        };
        if !state.enabled {
            return self.explain_tx_states();
        }
        let next = if state.timeline.current() == Some(a) {
            b
        } else {
            a
        };
        self.choose_tx_state(Some(next.clone()));
    }

    fn explain_tx_states(&mut self) {
        self.hearing.compare.window = true;
        let text = Msg::new(key::COMPARE_CHOOSE_FIRST).text(self.lang());
        (self.gui.chrome).push_status_toast(ToastSeverity::Warning, text);
    }

    /// Zgłoszenia własnego znaku trafiają do historii tylko podczas porównania.
    pub(crate) fn note_for_comparison(&mut self, reports: &[Heard], now: i64) {
        if self.hearing.compare.enabled {
            self.hearing.compare.history.extend(reports, now);
        }
    }

    /// Wynik po zmianie zgłoszeń, przełączeń, wyboru, lokatora albo bazy prefiksów.
    pub(crate) fn refresh_antenna_comparison(&mut self) {
        let prefixes = &self.services.prefix_matcher;
        let grid = &self.config.station.gridsquare;
        let minutes = self.config.antenna_compare.pair_minutes;
        let pair_secs = i64::from(minutes.clamp(1, MAX_PAIR_MINUTES)) * 60;
        let state = &mut self.hearing.compare;
        let (history, timeline) = (&state.history, &state.timeline);
        let key = (
            history.version(),
            timeline.version(),
            grid.clone(),
            prefixes.rules_version(),
            state.pair.clone(),
            pair_secs,
        );
        let pair = &state.pair;
        state.result.refresh(key, || {
            let [Some(a), Some(b)] = pair else {
                return Comparison::default();
            };
            let station = locator_to_coordinates(grid).ok();
            let azimuth = |heard: &Heard| {
                let exact = heard.locator.as_deref();
                let exact = exact.and_then(|grid| locator_to_coordinates(grid).ok());
                let there = exact.or_else(|| {
                    let found = prefixes.lookup(skimmer_base_call(&heard.receiver))?;
                    Some(Coordinates::new(found.latitude, found.longitude))
                })?;
                Some(calculate_bearing_deg(station?, there))
            };
            compare(history.iter(), timeline, (a, b), pair_secs, azimuth)
        });
    }

    /// Ile sekund skimmery RBN pominą jeszcze nadawanie na obecnej częstotliwości.
    pub(crate) fn rbn_repeat_wait(&self) -> Option<i64> {
        if !self.cat.vfo.frequency_known {
            return None;
        }
        let now = self.feeds.clock.now().unix;
        let reports = self.hearing.compare.history.iter();
        rbn_wait_secs(reports, self.cat.rig_state.frequency_hz, now)
    }

    /// `MY_ANTENNA` nowego QSO z formularza albo okna zawodów: antena z wybranego stanu, gdy
    /// operator włączył wpisywanie. Opis mocy nie trafia do nazwy anteny.
    pub(crate) fn my_antenna(&self) -> Option<String> {
        let (settings, state) = (&self.config.antenna_compare, &self.hearing.compare);
        if !settings.write_my_antenna || !state.enabled {
            return None;
        }
        let current = state.timeline.current()?;
        let chosen = settings.states.iter().find(|s| s.name() == current)?;
        let antenna = chosen.antenna.trim();
        (!antenna.is_empty()).then(|| antenna.to_string())
    }
}
