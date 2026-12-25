// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Gdzie teraz zawołać?”: zbiera dane o stacjach ze spotów i liczy listę. Punkty są w
//! [`crate::core::call_advice`]. Liczenie niczego nie stroi, nie obraca i nie nadaje.

use super::super::SpLogApp;
use super::super::app_solar::utc_hour_and_day;
use super::super::app_spot_alerts::home_call;
use crate::cluster::aggregator::{NearReport, SpotSource};
use crate::cluster::rbn::skimmer_base_call;
use crate::cluster::telnet::DxSpot;
use crate::core::awards::views::mode_class;
use crate::core::call_advice::{
    Candidate, Facts, HeardHere, HeardThere, MAX_SPOT_MINUTES, MyReports, Need, Score, Twilight,
    best, twilight,
};
use crate::core::geo::{Coordinates, locator_to_coordinates};
use crate::core::i18n::{Key, key};
use crate::core::log_index::loader::steps;
use crate::core::map_projection::Route;
use crate::core::propagation::{BandOpeningStatus, HF_BANDS, PropagationEngine};
use crate::core::spot_need::known_band;
use crate::gui::state::call_advice::{Advice, AdviceKey};
use std::collections::HashMap;
use std::time::Duration;

/// Lista liczy się najwyżej tak często, choćby spotów przybywało co chwilę.
pub(crate) const ADVICE_STEP: Duration = Duration::from_secs(10);
/// Na jak długo operator ukrywa stację.
pub(crate) const HIDE_SECS: i64 = 3600;

/// To, co zależy tylko od pasma i miejsca stacji.
#[derive(Clone, Copy)]
struct Path {
    heard_there: Option<HeardThere>,
    model: Option<(u32, BandOpeningStatus)>,
    twilight: Option<Twilight>,
}

impl SpLogApp {
    /// Zapamiętuje, kto zgłosił stację, gdy spot wchodzi na listę. Dekod z WSJT-X to własny
    /// odbiornik operatora.
    pub(crate) fn note_reporter(&self, spot: &mut DxSpot) {
        let own = spot.origin.source == SpotSource::Wsjtx;
        let by = skimmer_base_call(&spot.spotter).to_string();
        let km = match &spot.rbn {
            _ if own => Some(0),
            Some(rbn) => rbn.distance_km,
            // Własny wpis i samospot nie mówią, że ktoś w okolicy słyszy stację.
            None if by.is_empty()
                || self.is_own_call(&by)
                || home_call(&by).eq_ignore_ascii_case(home_call(&spot.dx_call)) =>
            {
                None
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            None => (self.distance_to_callsign_km(&by)).map(|km| km.round() as u32),
        };
        spot.origin.nearest = km.filter(|_| !spot.origin.history).map(|km| {
            Box::new(NearReport {
                by,
                own,
                km,
                at: spot.received_at,
            })
        });
    }

    fn advice_key(&self, now: i64) -> AdviceKey {
        AdviceKey {
            spots: self.cluster.spots.version(),
            log: self.log_view.log_revision,
            ratings: (
                self.cluster.needed.version(&self.active_journal.id),
                self.cluster.contest.session.current_version(),
            ),
            hearing: self.hearing.set.version(),
            minute: now.div_euclid(60),
            grid: self.config.station.gridsquare.clone(),
            hidden: self.cluster.advice.hidden.len(),
        }
    }

    /// Przelicza listę po zmianie danych, najwyżej raz na [`ADVICE_STEP`] i nigdy, gdy operator
    /// ją wskazuje. Zmiana ustawień listy liczy od razu.
    pub(crate) fn refresh_call_advice(&mut self) -> Option<Duration> {
        let now = self.feeds.clock.now();
        let key = self.advice_key(now.unix);
        let state = &mut self.cluster.advice;
        let changed = state.settings.as_ref() != Some(&self.config.call_advice);
        state.waiting = false;
        if !changed {
            if state.key.as_ref() == Some(&key) {
                return None;
            }
            if state.held {
                state.waiting = true;
                return None;
            }
            let since = state.computed.map(|at| now.mono.saturating_sub(at));
            if let Some(left) = since.and_then(|since| ADVICE_STEP.checked_sub(since))
                && !left.is_zero()
            {
                return Some(left);
            }
        }
        state.hidden.retain(|_, until| *until > now.unix);
        state.settings = Some(self.config.call_advice.clone());
        state.computed = Some(now.mono);
        state.builds += 1;
        let list = self.call_advice(now.unix);
        let empty = list.is_empty().then(|| self.why_no_advice());
        // Klucz po liczeniu: ukryte stacje mogły wygasnąć.
        let key = self.advice_key(now.unix);
        let state = &mut self.cluster.advice;
        (state.list, state.empty, state.key) = (list, empty, Some(key));
        None
    }

    /// Dziennik jeszcze się wczytuje, więc program nie wie, co jest potrzebne.
    fn needs_are_loading(&self) -> bool {
        self.log.pending_steps & steps::INDEX != 0
            || self.cluster.needed.version(&self.active_journal.id) == 0
    }

    fn why_no_advice(&self) -> Key {
        if self.needs_are_loading() {
            key::ADVICE_EMPTY_LOADING
        } else if !self.cluster.connected && self.cluster.spots.is_empty() {
            key::ADVICE_EMPTY_CLUSTER
        } else {
            key::ADVICE_EMPTY_NOTHING
        }
    }

    fn call_advice(&mut self, now: i64) -> Vec<Advice> {
        if self.needs_are_loading() {
            return Vec::new();
        }
        self.refresh_spot_statuses();
        self.refresh_spot_refs();
        self.refresh_hearing_rows();
        let settings = &self.config.call_advice;
        let max_age = i64::from(settings.spot_minutes.clamp(1, MAX_SPOT_MINUTES)) * 60;
        let mine = MyReports::new(&self.hearing.rows, now);
        let station = locator_to_coordinates(&self.config.station.gridsquare).ok();
        let mut paths: HashMap<(String, String, [u64; 2]), Path> = HashMap::new();
        let mut candidates = Vec::new();
        for (index, spot) in self.cluster.spots.iter().enumerate() {
            let call = spot.dx_call.trim();
            let too_old = now - spot.received_at > max_age;
            if too_old || spot.origin.history || known_band(&spot.band).is_none() {
                continue;
            }
            let class = self.spot_mode(spot).map(|mode| mode_class(mode.log_mode()));
            let wanted = settings.allows(&spot.band, class);
            let hidden = self.cluster.advice.hidden.contains_key(call);
            if !wanted || hidden || self.is_own_call(call) {
                continue;
            }
            let rating = self.listed_rating(index);
            let refs = self.cluster.awards.refs.list.get(index);
            let new = refs.and_then(|refs| refs.iter().find(|(_, new)| *new));
            let need = Need {
                award: rating.assessment.need,
                contest: rating.contest,
                reference: new.map(|(r, _)| format!("{} {}", r.program.label(), r.reference)),
            };
            if need.points() == 0 {
                continue;
            }
            let country = self.country_of(call);
            let there = spot.coords.map(|[lat, lon]| Coordinates::new(lat, lon));
            let place = spot.coords.unwrap_or([f64::NAN; 2]).map(f64::to_bits);
            let path =
                *(paths.entry((spot.band.clone(), country.clone(), place))).or_insert_with(|| {
                    Path {
                        heard_there: mine.near(&spot.band, &country, there),
                        ..self.model_path(station, there, spot, now)
                    }
                });
            let facts = Facts {
                need,
                heard_here: spot.origin.nearest.as_deref().map(|near| HeardHere {
                    by: near.by.clone(),
                    km: (!near.own).then_some(near.km),
                    at: near.at,
                }),
                heard_there: path.heard_there,
                model_pct: path.model.map(|(percent, _)| percent),
                twilight: path.twilight,
                at: spot.received_at,
            };
            candidates.push(Candidate {
                index,
                call: call.to_string(),
                score: Score::of(&facts, now, max_age),
                facts,
            });
        }
        let advice = |candidate: Candidate| {
            let spot = self.cluster.spots[candidate.index].clone();
            let country = self.country_of(&candidate.call);
            let place = spot.coords.unwrap_or([f64::NAN; 2]).map(f64::to_bits);
            let path = paths.get(&(spot.band.clone(), country.clone(), place));
            let there = spot.coords.map(|[lat, lon]| Coordinates::new(lat, lon));
            Advice {
                route: station.zip(there).map(|(a, b)| Route::between(a, b)),
                model: path.and_then(|path| path.model).map(|(_, status)| status),
                spot,
                country,
                facts: candidate.facts,
                score: candidate.score,
            }
        };
        best(candidates).into_iter().map(advice).collect()
    }

    fn country_of(&self, call: &str) -> String {
        let found = self.services.prefix_matcher.lookup(call);
        found.map(|found| found.country).unwrap_or_default()
    }

    /// Model propagacji i zmierzch; bez miejsc albo danych o Słońcu nie ma liczby.
    fn model_path(
        &self,
        station: Option<Coordinates>,
        there: Option<Coordinates>,
        spot: &DxSpot,
        now: i64,
    ) -> Path {
        let unknown = Path {
            heard_there: None,
            model: None,
            twilight: None,
        };
        let Some((here, there)) = station.zip(there) else {
            return unknown;
        };
        let (hour, day) = utc_hour_and_day(now);
        // Model zna tylko pasma od 160 do 6 m.
        let band = HF_BANDS.iter().find(|(name, _)| *name == spot.band);
        let model = band.zip(self.solar.weather.indices(now).ok());
        let model = model.map(|(&(_, mhz), indices)| {
            let (sfi, k) = (indices.sfi, indices.k_index);
            let forecast = PropagationEngine::calculate(here, there, mhz, sfi, k, hour, day);
            (u32::from(forecast.reliability_pct), forecast.status)
        });
        Path {
            model,
            twilight: Some(twilight(
                here,
                there,
                spot.frequency_khz / 1000.0,
                (day, hour),
            )),
            ..unknown
        }
    }

    pub(crate) fn hide_advice(&mut self, call: &str) {
        let until = self.feeds.clock.now().unix + HIDE_SECS;
        self.cluster.advice.hidden.insert(call.to_string(), until);
    }
}
