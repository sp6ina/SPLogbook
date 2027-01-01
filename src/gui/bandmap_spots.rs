// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spoty na panoramie pasma (`v1.6.0` #1, `1C.2`): wiek spotu, kolor blednący z wiekiem,
//! podpowiedź oraz skok do sąsiedniej potrzebnej stacji.

use crate::cluster::telnet::DxSpot;
use crate::core::bandmap_view::{BandSource, resolve_band};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::app::SpLogApp;
use crate::gui::bandmap::{BandmapAction, apply_bandmap_action, spot_hz};
use crate::gui::contest_spot_view::status_lines;
use crate::gui::state::ToastSeverity;
use crate::gui::state::spot_filter::SpotFilter;
use crate::gui::state::spot_mark::{SpotMark, SpotRating};
use crate::gui::theme::contrast::contrast_ratio;
use eframe::egui::Color32;

/// Spot jest „nowy” krócej niż tyle sekund od pierwszego zgłoszenia.
pub(crate) const NEW_SPOT_SECS: i64 = 3 * 60;
/// Liczba poziomów blednięcia (poziom 0 = pełny kolor).
pub(crate) const FADE_LEVELS: u8 = 4;
/// Najmniejszy kontrast etykiety spotu z tłem (WCAG AA dla tekstu).
pub(crate) const MIN_CONTRAST: f32 = 4.5;
/// Odległość od VFO, w której stację uważa się za już dostrojoną.
const TUNED_HZ: u64 = 100;

/// Wiek spotu w chwili rysowania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpotAge {
    /// Pierwsze zgłoszenie młodsze niż [`NEW_SPOT_SECS`]. Ponowne zgłoszenie nie robi ze spotu
    /// nowości.
    pub is_new: bool,
    /// Poziom blednięcia: ułamek najdłuższego wieku listy od ostatniego zgłoszenia.
    pub level: u8,
    /// Za ile sekund zmieni się `is_new` albo `level`; `None` — już się nie zmieni.
    pub changes_in: Option<i64>,
}

pub(crate) fn spot_age(spot: &DxSpot, max_age_secs: i64, now: i64) -> SpotAge {
    let since_first = now - spot.origin.first_seen;
    let since_last = (now - spot.received_at).max(0);
    let is_new = since_first < NEW_SPOT_SECS;
    let levels = i64::from(FADE_LEVELS);
    let max_age = max_age_secs.max(1);
    let level = (since_last * levels / max_age).min(levels - 1);
    // Pierwsza sekunda następnego poziomu (zaokrąglenie w górę).
    let next_level = (level + 1 < levels)
        .then(|| ((level + 1) * max_age + levels - 1) / levels + spot.received_at - now);
    let until_old = is_new.then_some(NEW_SPOT_SECS - since_first);
    SpotAge {
        is_new,
        level: level as u8,
        changes_in: match (until_old, next_level) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        },
    }
}

/// Kolor statusu przybliżony do tła według poziomu [`SpotAge::level`], najwyżej do granicy
/// [`MIN_CONTRAST`].
pub(crate) fn faded(color: Color32, background: Color32, level: u8) -> Color32 {
    const STEP: f32 = 0.05;
    let mut mix = f32::from(level) * 0.15;
    while mix > 0.0 {
        let blended = color.lerp_to_gamma(background, mix);
        if contrast_ratio(blended, background) >= MIN_CONTRAST {
            return blended;
        }
        mix -= STEP;
    }
    color
}

/// Kierunek skoku po skali częstotliwości.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpDirection {
    Previous,
    Next,
}

/// Następna albo poprzednia stacja z `stations` (rosnąco według częstotliwości i znaku)
/// względem VFO, z zawijaniem na końcu pasma. `last` to cel poprzedniego skoku: dopóki VFO na
/// nim stoi, kilka stacji na jednej częstotliwości jest odwiedzanych po kolei.
pub(crate) fn jump_target<'a>(
    stations: &[(u64, &'a str)],
    vfo_hz: u64,
    last: Option<(u64, &str)>,
    direction: JumpDirection,
) -> Option<(u64, &'a str)> {
    let here = last.filter(|(hz, _)| hz.abs_diff(vfo_hz) <= TUNED_HZ);
    match direction {
        JumpDirection::Next => stations
            .iter()
            .find(|station| match here {
                Some(here) => **station > here,
                None => station.0 > vfo_hz + TUNED_HZ,
            })
            .or(stations.first()),
        JumpDirection::Previous => stations
            .iter()
            .rev()
            .find(|station| match here {
                Some(here) => **station < here,
                None => station.0 + TUNED_HZ < vfo_hz,
            })
            .or(stations.last()),
    }
    .copied()
}

/// Podpowiedź spotu na panoramie: znak, częstotliwość, wiek, zgłaszający i powód.
pub(crate) fn spot_tooltip(app: &SpLogApp, spot: &DxSpot, rating: SpotRating) -> Vec<String> {
    let lang = app.gui.appearance.language;
    let now = jiff::Timestamp::now().as_second();
    let age = spot_age(spot, app.config.cluster_spots.max_age_secs(), now);
    let mut lines = vec![format!("{} · {:.1} kHz", spot.dx_call, spot.frequency_khz)];
    if age.is_new {
        lines.push(
            Msg::new(key::BANDMAP_TIP_NEW)
                .arg("minutes", NEW_SPOT_SECS / 60)
                .text(lang),
        );
    }
    lines.push(match (now - spot.received_at) / 60 {
        ..1 => tr(key::BANDMAP_TIP_AGE_NOW, lang).to_string(),
        minutes => Msg::new(key::BANDMAP_TIP_AGE)
            .arg("minutes", minutes)
            .text(lang),
    });
    lines.push(format!(
        "{}: {}",
        tr(key::CLUSTER_SPOTTER, lang),
        spot.spotter
    ));
    lines.extend(status_lines(app, spot, rating));
    lines
}

/// Liczba spotów według statusu, np. „nowy kraj (ATNO): 2, nowe pasmo: 1”.
pub(crate) fn status_summary(marks: &[SpotMark], lang: Language) -> String {
    SpotMark::all()
        .filter_map(|mark| {
            let same = |other: &&SpotMark| other.index() == mark.index();
            let count = marks.iter().filter(same).count();
            (count > 0).then(|| format!("{}: {count}", mark.name(lang)))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl SpLogApp {
    /// Filtr statusu panoramy: ten z listy klastra, chyba że operator wyłączył go na panoramie.
    pub(crate) fn bandmap_status_filter(&self) -> SpotFilter {
        if self.config.bandmap.ignore_status_filter {
            SpotFilter::NONE
        } else {
            self.active_status_filter()
        }
    }

    /// Skrót, paleta poleceń i przyciski panoramy: stroi do następnej albo poprzedniej
    /// potrzebnej stacji na paśmie VFO, a w zawodach do mnożnika albo — zależnie od ustawienia —
    /// każdej stacji do zrobienia. Droga jest ta sama co przycisku `QSY`
    /// ([`BandmapAction::TuneSpot`]); bez celu — komunikat, bez strojenia.
    pub(crate) fn jump_to_needed_spot(&mut self, direction: JumpDirection) {
        if self.shows_contest_statuses() && self.contest_spots().is_none() {
            // Bez QSO sesji wiadomo tylko, co jest potrzebne do dyplomów.
            let loading = tr(key::CONTEST_SPOTS_LOADING, self.gui.appearance.language);
            self.gui
                .chrome
                .push_status_toast(ToastSeverity::Info, loading);
            return;
        }
        let vfo_hz = self.cat.rig_state.frequency_hz;
        let band = resolve_band(&BandSource::Auto, vfo_hz, self.entry.live_band());
        self.refresh_spot_statuses();
        let filter = self.bandmap_status_filter();
        let every_station = self.config.cluster_spots.contest_jump_all;
        let range = band.min_freq_hz..=band.max_freq_hz;
        let mut stations: Vec<(u64, &str)> = self
            .cluster
            .spots
            .iter()
            .zip(&self.cluster.statuses.list)
            .filter(|(_, rating)| {
                let mark = rating.mark();
                mark.is_jump_target(every_station) && filter.shows(mark)
            })
            .filter(|(spot, _)| {
                !self.hides_without_lotw(&spot.dx_call) && !self.hides_without_ag(&spot.dx_call)
            })
            .map(|(spot, _)| (spot_hz(spot), spot.dx_call.as_str()))
            .filter(|(hz, _)| range.contains(hz))
            .collect();
        stations.sort_unstable();
        let last = self.cluster.last_jump.as_ref();
        let last = last.map(|(hz, call)| (*hz, call.as_str()));
        let target = jump_target(&stations, vfo_hz, last, direction).and_then(|(hz, call)| {
            let mut spots = self.cluster.spots.iter();
            spots.find(|spot| spot.dx_call == call && spot_hz(spot) == hz)
        });
        if let Some(spot) = target.cloned() {
            self.cluster.last_jump = Some((spot_hz(&spot), spot.dx_call.clone()));
            apply_bandmap_action(self, BandmapAction::TuneSpot(Box::new(spot)));
            return;
        }
        let lang = self.gui.appearance.language;
        let loaded = self.cluster.needed.snapshot(&self.active_journal.id);
        let in_contest = self.contest_spots().is_some();
        let message = if in_contest || loaded.is_some() {
            let text = if in_contest {
                key::CONTEST_SPOTS_NONE_LEFT
            } else {
                key::BANDMAP_NO_NEEDED
            };
            Msg::new(text).arg("band", band.name).text(lang)
        } else {
            tr(key::CLUSTER_WHY_LOADING, lang).to_string()
        };
        self.gui
            .chrome
            .push_status_toast(ToastSeverity::Info, message);
    }
}

#[cfg(test)]
#[path = "bandmap_spots_tests.rs"]
mod tests;
