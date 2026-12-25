// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista stacji słyszanych przez WSJT-X / JTDX (`v1.6.0` #4, `4A`): ocena, dane stacji, filtry,
//! kolejność i alerty z dekodów. Ocena jest ta sama co odznaka spotu ([`SpLogApp::assess_spot`]).

use super::SpLogApp;
use crate::cluster::aggregator::{SpotOrigin, SpotSource};
use crate::cluster::telnet::DxSpot;
use crate::core::awards::Sponsor;
use crate::core::geo::{
    Coordinates, calculate_bearing_deg, calculate_distance_km, locator_to_coordinates,
};
use crate::core::lotw_users::LotwUser;
use crate::core::spot_alert::Continent;
use crate::core::worked_squares::Square;
use crate::digital::callers::{DirectionFacts, Doing, decode_moment, direction};
use crate::digital::callers_view::{CallerColumn, FilterFacts, HiddenBy};
use crate::digital::wsjtx::WsjtxDecode;
use crate::gui::state::callers::{CallerInfo, CallerRow, HearsMe, InfoBasis, Place, ViewKey};
use crate::gui::state::spot_filter::StatusFilter;
use crate::gui::state::spot_mark::SpotMark;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

/// „Słyszy mnie”: zgłoszenia nie starsze niż godzina.
const HEARD_SECS: i64 = 3600;
/// Co ile sekund ustępują stacje, które ucichły.
const PRUNE_SECS: i64 = 5;

impl SpLogApp {
    /// Znak, którym nadaje ten program; bez niego znak stacji z ustawień.
    fn digital_call(&self, program: &str) -> String {
        let reported = self.digital.wsjtx.clients.get(program);
        reported
            .map(|status| status.de_call.trim())
            .filter(|call| !call.is_empty())
            .unwrap_or(&self.config.station.callsign)
            .to_ascii_uppercase()
    }

    /// Dekod na liście stacji. Powtórzony (Replay) dostaje swoją dawną godzinę.
    pub(super) fn add_caller(&mut self, decode: &WsjtxDecode, band: &str, mode: &str, now: i64) {
        if decode.off_air {
            return;
        }
        let at = if decode.is_new {
            now
        } else {
            decode_moment(decode.time_ms, now)
        };
        if now - at > self.config.callers.max_age_secs() {
            return;
        }
        let own_call = self.digital_call(&decode.id);
        let list = &mut self.digital.wsjtx.callers.list;
        let Some(added) = list.add(decode, band, mode, &own_call, at) else {
            return;
        };
        let row = &list.rows()[added.index];
        self.digital.wsjtx.queue.list.observe(row);
        if let Some(grid) = &row.grid {
            let squares = &mut self.digital.wsjtx.squares;
            squares.add(grid, &row.band, &row.call, row.last.snr, at);
        }
        let info = self.caller_info(added.index);
        self.digital.wsjtx.callers.list.rows_mut()[added.index].info = info;
    }

    /// Dane stacji na pozycji `index` listy. Ocena pochodzi z pamięci odznak, więc liczy się raz.
    fn caller_info(&mut self, index: usize) -> CallerInfo {
        let row = &self.digital.wsjtx.callers.list.rows()[index];
        let (call, band, mode) = (row.call.clone(), row.band.clone(), row.mode.clone());
        let grid = row.grid.clone();
        let to = match &row.doing {
            Doing::Cq { to } => to.clone(),
            _ => None,
        };
        let mode = Some(mode.trim()).filter(|mode| !mode.is_empty());
        let rating = self.station_rating(&call, &band, mode);

        let prefixes = &self.services.prefix_matcher;
        let country = prefixes.lookup(&call);
        let own_country = prefixes.lookup(&self.config.station.callsign);
        let direction = direction(
            to.as_deref(),
            &DirectionFacts {
                own_dxcc: own_country.as_ref().map(|own| own.dxcc),
                own_continent: own_country.as_ref().map(|own| own.continent.as_str()),
                sender_continent: country.as_ref().map(|there| there.continent.as_str()),
            },
            |prefix| prefixes.lookup(prefix).map(|info| info.dxcc),
        );
        let exact = grid
            .as_deref()
            .and_then(|grid| locator_to_coordinates(grid).ok());
        let there = exact.or_else(|| {
            let country = country.as_ref()?;
            Some(Coordinates::new(country.latitude, country.longitude))
        });
        let here = locator_to_coordinates(&self.config.station.gridsquare).ok();
        let place = here.zip(there).map(|(here, there)| Place {
            km: calculate_distance_km(here, there),
            azimuth: calculate_bearing_deg(here, there),
            exact: exact.is_some(),
        });
        let snapshot = self.cluster.needed.snapshot(&self.active_journal.id);
        let square = grid.as_deref().and_then(Square::of).map(|square| {
            let squares = snapshot.map(|snapshot| snapshot.squares());
            let status = squares.map(|squares| squares.status(&band, square, Sponsor::Any));
            // Bez pasma nie wiadomo, czy kwadrat jest nowy.
            (square, status.filter(|_| !band.is_empty()))
        });
        let alerts = &self.cluster.alerts;
        CallerInfo {
            rating,
            continent: country
                .as_ref()
                .and_then(|country| Continent::from_code(&country.continent)),
            country: country.map(|country| country.country),
            place: place.filter(|place| place.km.is_finite()),
            square,
            lotw: alerts.lotw.find(&call),
            eqsl_ag: alerts.eqsl_ag.find(&call),
            direction,
            hears_me: None,
        }
    }

    /// Praca listy w klatce: ustępują stacje, które ucichły, a po zmianie dziennika, zasad oceny,
    /// list użytkowników albo własnej stacji dane wszystkich liczą się od nowa.
    pub(super) fn refresh_callers(&mut self, now: i64) {
        let state = &mut self.digital.wsjtx.callers;
        if state.list.rows().is_empty() {
            return;
        }
        if now.abs_diff(state.pruned) >= PRUNE_SECS as u64 {
            state.pruned = now;
            state.list.prune(now, self.config.callers.max_age_secs());
        }
        let station = &self.config.station;
        let alerts = &self.cluster.alerts;
        let basis: InfoBasis = (
            self.cluster.badge_epoch,
            alerts.lotw.version(),
            alerts.eqsl_ag.version(),
            station.callsign.clone(),
            station.gridsquare.clone(),
        );
        if self.digital.wsjtx.callers.basis.as_ref() == Some(&basis) {
            return;
        }
        self.digital.wsjtx.callers.basis = Some(basis);
        for index in 0..self.digital.wsjtx.callers.list.rows().len() {
            let info = self.caller_info(index);
            self.digital.wsjtx.callers.list.rows_mut()[index].info = info;
        }
    }

    /// Kto słyszał operatora w ostatniej godzinie: najnowsze zgłoszenie na znak i pasmo.
    fn heard_me(&self, now: i64) -> HashMap<(String, String), HearsMe> {
        let mut heard: HashMap<(String, String), HearsMe> = HashMap::new();
        for report in self.hearing.set.iter() {
            if now - report.at > HEARD_SECS {
                continue;
            }
            let latest = HearsMe {
                at: report.at,
                snr_db: report.snr_db,
                source: report.source,
            };
            let key = (
                report.receiver.to_ascii_uppercase(),
                report.band().to_ascii_lowercase(),
            );
            let known = heard.entry(key).or_insert(latest);
            if known.at < latest.at {
                *known = latest;
            }
        }
        heard
    }

    /// Układa widok listy: filtry i kolejność. Liczone tylko po zmianie. Dopóki operator wskazuje
    /// listę (`held`), zmienia ją tylko zmiana ustawień.
    pub(crate) fn refresh_caller_view(&mut self, now: i64, held: bool) {
        let state = &self.digital.wsjtx.callers;
        let key = ViewKey {
            list: state.list.version(),
            hearing: self.hearing.set.version(),
            minute: now.div_euclid(60),
            settings: self.config.callers.clone(),
            square: state.square.clone(),
        };
        let current = state.key.as_ref() == Some(&key);
        let same_settings = state
            .key
            .as_ref()
            .is_some_and(|shown| shown.settings == key.settings && shown.square == key.square);
        let state = &mut self.digital.wsjtx.callers;
        state.held = held;
        state.waiting = held && !current && same_settings;
        if current || state.waiting {
            return;
        }
        let heard = self.heard_me(now);
        let settings = &self.config.callers;
        let rated = self
            .cluster
            .needed
            .snapshot(&self.active_journal.id)
            .is_some();
        let lotw_known = self.cluster.alerts.lotw.users().is_some();
        let ag_known = self.cluster.alerts.eqsl_ag.users().is_some();
        let state = &mut self.digital.wsjtx.callers;
        let (mut bands, mut programs) = (BTreeSet::new(), BTreeSet::new());
        state.hidden.clear();
        let mut shown = Vec::new();
        for row in state.list.rows() {
            bands.insert(row.band.clone());
            programs.insert(row.client.clone());
            let info = &row.info;
            let facts = FilterFacts {
                program: &row.client,
                band: &row.band,
                continent: info.continent,
                calls_cq: matches!(row.doing, Doing::Cq { .. }),
                calls_me: row.doing == Doing::CallsMe,
                snr: row.last.snr,
                lotw: lotw_known.then_some(matches!(info.lotw, Some(LotwUser::Exact(_)))),
                eqsl_ag: ag_known.then_some(info.eqsl_ag.is_some_and(|ag| !ag.base_call)),
                needed: rated.then(|| is_needed(info.rating.mark())),
            };
            let hidden = if settings.is_hidden(&row.call, now) {
                Some(HiddenBy::Operator)
            } else if state.square.as_ref().is_some_and(|(square, band)| {
                let grid = row.grid.as_deref().unwrap_or_default();
                !(grid.len() >= square.len()
                    && grid.is_char_boundary(square.len())
                    && grid[..square.len()].eq_ignore_ascii_case(square)
                    && row.band.eq_ignore_ascii_case(band))
            }) {
                Some(HiddenBy::Square)
            } else {
                settings.filter.hides(&facts)
            };
            if let Some(by) = hidden {
                *state.hidden.entry(by).or_default() += 1;
                continue;
            }
            let mut row = row.clone();
            let key = (row.call.clone(), row.band.to_ascii_lowercase());
            row.info.hears_me = heard.get(&key).copied();
            shown.push(row);
        }
        shown.sort_by(|a, b| compare(settings.sort, settings.descending, a, b));
        state.shown = shown;
        bands.remove("");
        state.bands = bands.into_iter().collect();
        state.programs = programs.into_iter().collect();
        state.key = Some(key);
        state.rebuilds += 1;
    }

    /// Dekod jako spot: stacja `call` na częstotliwości, na której ją słychać. `None`, dopóki
    /// program nie podał częstotliwości wybierania.
    pub(crate) fn decode_spot(&self, decode: &WsjtxDecode, call: &str, now: i64) -> Option<DxSpot> {
        let status = self.digital.wsjtx.clients.get(&decode.id)?;
        if status.dial_freq == 0 {
            return None;
        }
        let freq_hz = status
            .dial_freq
            .saturating_add(u64::from(decode.delta_freq));
        #[allow(clippy::cast_precision_loss)]
        let frequency_khz = freq_hz as f64 / 1000.0;
        let mode = status.mode.trim().to_ascii_uppercase();
        let comment = format!("{mode} {:+} dB {}", decode.snr, decode.message);
        Some(DxSpot {
            spotter: decode.id.clone(),
            frequency_khz,
            dx_call: call.to_ascii_uppercase(),
            comment: comment.trim().to_string(),
            time_utc: decode.time_hhmmss().chars().take(4).collect(),
            band: crate::cluster::telnet::band_for_freq_khz(frequency_khz),
            is_ft8: matches!(mode.as_str(), "FT8" | "FT4"),
            // Dekod programu, nie zgłoszenie człowieka (filtr „HUMAN” klastra).
            is_skimmer: true,
            received_at: now,
            coords: None,
            awards: crate::cluster::spot_awards::SpotAwards::default(),
            origin: SpotOrigin::new(SpotSource::Wsjtx),
            rbn: None,
        })
    }

    /// Alert z dekodu, który nie trafia na listę spotów. CQ, które na nią trafia, alarmuje jako
    /// spot, więc jeden dekod nie daje dwóch alertów.
    pub(super) fn alert_on_decode(&mut self, decode: &WsjtxDecode, now: i64) {
        let as_spot = self.config.cluster_spots.wsjtx_cq_spots && decode.cq_caller().is_some();
        if !self.config.callers.alerts || !decode.is_new || decode.off_air || as_spot {
            return;
        }
        let own_call = self.digital_call(&decode.id);
        let Some((call, doing)) = crate::digital::callers::read_message(&decode.message, &own_call)
        else {
            return;
        };
        if self.is_own_call(&call) {
            return;
        }
        let Some(spot) = self.decode_spot(decode, &call, now) else {
            return;
        };
        let mode = self.digital.wsjtx.clients.get(&decode.id);
        let mode = mode.map(|status| status.mode.trim().to_string());
        let mode = mode.as_deref().filter(|mode| !mode.is_empty());
        let rating = self.station_rating(&call, &spot.band, mode);
        self.alert_on_heard_station(&spot, rating, doing == Doing::CallsMe, now);
    }

    /// Kliknięcie „Odpowiedz” przy stacji o tym numerze: jej ostatnie CQ.
    pub fn reply_to_caller(&mut self, number: u64) {
        let state = &self.digital.wsjtx.callers;
        let shown = || state.shown.iter().find(|row| row.number == number);
        let row = state.list.find(number).or_else(shown);
        if let Some((decode, _)) = row.and_then(|row| row.last_cq.clone()) {
            self.send_wsjtx_reply(&decode);
        }
    }

    /// Ukrywa stację na liście do chwili `until` albo na stałe.
    pub(crate) fn hide_caller(&mut self, call: &str, until: Option<i64>) {
        self.config.callers.hide(call, until);
        self.save_station_config();
    }
}

/// Czy stacja jest potrzebna: do dyplomów jak filtr spotów „potrzebne”, a w zawodach każda, z
/// którą QSO się policzy.
pub(super) fn is_needed(mark: SpotMark) -> bool {
    match mark {
        SpotMark::Award(kind) => StatusFilter::Needed.shows(kind),
        SpotMark::Contest { need, atno } => need.is_workable() || atno,
    }
}

fn doing_order(row: &CallerRow) -> u8 {
    match row.doing {
        Doing::CallsMe => 0,
        Doing::Cq { .. } => 1,
        Doing::Finishing { .. } => 2,
        Doing::InQso { .. } => 3,
    }
}

/// Porównanie wartości, które mogą być nieznane; nieznana jest zawsze na końcu.
fn known<T: PartialOrd>(
    a: Option<T>,
    b: Option<T>,
    directed: impl Fn(Ordering) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => directed(a.partial_cmp(&b).unwrap_or(Ordering::Equal)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Kolejność dwóch stacji. Stacje bez danych w tej kolumnie są zawsze na końcu, a równe układa
/// ostatni dekod.
fn compare(column: CallerColumn, descending: bool, a: &CallerRow, b: &CallerRow) -> Ordering {
    let directed = |order: Ordering| if descending { order.reverse() } else { order };
    let (ai, bi) = (&a.info, &b.info);
    let order = match column {
        CallerColumn::Call => directed(a.call.cmp(&b.call)),
        CallerColumn::Doing => directed(doing_order(a).cmp(&doing_order(b))),
        CallerColumn::Need | CallerColumn::Why => {
            directed(ai.rating.mark().index().cmp(&bi.rating.mark().index()))
        }
        CallerColumn::Country => known(ai.country.as_ref(), bi.country.as_ref(), directed),
        CallerColumn::Grid => known(a.grid.as_ref(), b.grid.as_ref(), directed),
        CallerColumn::Distance => known(ai.place.map(|p| p.km), bi.place.map(|p| p.km), directed),
        CallerColumn::Azimuth => known(
            ai.place.map(|p| p.azimuth),
            bi.place.map(|p| p.azimuth),
            directed,
        ),
        CallerColumn::Snr => directed(a.last.snr.cmp(&b.last.snr)),
        CallerColumn::BestSnr => directed(a.best_snr.cmp(&b.best_snr)),
        CallerColumn::Df => directed(a.last.delta_freq.cmp(&b.last.delta_freq)),
        CallerColumn::Lotw => known(
            ai.lotw.map(LotwUser::last_upload),
            bi.lotw.map(LotwUser::last_upload),
            directed,
        ),
        CallerColumn::EqslAg => known(
            ai.eqsl_ag.map(|ag| ag.last_upload),
            bi.eqsl_ag.map(|ag| ag.last_upload),
            directed,
        ),
        CallerColumn::Contest => known(
            ai.rating.contest.map(|need| need as u8),
            bi.rating.contest.map(|need| need as u8),
            directed,
        ),
        CallerColumn::HearsMe => known(
            ai.hears_me.map(|heard| heard.at),
            bi.hears_me.map(|heard| heard.at),
            directed,
        ),
        CallerColumn::Band => directed(a.band.cmp(&b.band)),
        CallerColumn::Program => directed(a.client.cmp(&b.client)),
        CallerColumn::Since => directed(a.first_at.cmp(&b.first_at)),
        CallerColumn::Age => directed(b.last_at.cmp(&a.last_at)),
    };
    order
        .then_with(|| b.last_at.cmp(&a.last_at))
        .then_with(|| a.number.cmp(&b.number))
}
