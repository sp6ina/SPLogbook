// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cloud::noaa::{NoaaFeed, NoaaState};
use crate::core::propagation::{BandOpeningStatus, BandOutlook};
use crate::core::propagation_history::PropagationHistory;
use crate::core::space_weather::wwv::WwvReport;
use crate::core::space_weather::{Indices, MissingIndices, Source, SpaceWeather};
use std::sync::Arc;

/// Od czego zależą prognozy pasm: wskaźniki, czas (z dokładnością do minuty),
/// lokator operatora i lokator korespondenta (pusty = kontynenty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolarCacheKey {
    pub indices: Indices,
    pub minute: i64,
    pub my_locator: String,
    pub dx_locator: String,
}

pub type SolarCacheEntry = (SolarCacheKey, Vec<BandOutlook>);

/// Pilnuje, które pasma się otworzyły: porównuje tylko prognozy tego samego pytania.
#[derive(Debug, Clone, Default)]
pub struct BandWatch {
    previous: Option<Watched>,
}

/// Lokator operatora i źródła wskaźników; ich zmiana to nowy punkt odniesienia.
type WatchBasis = (String, (Source, Source));

#[derive(Debug, Clone)]
struct Watched {
    minute: i64,
    basis: WatchBasis,
    bands: Vec<(&'static str, BandOpeningStatus)>,
}

impl BandWatch {
    /// Po dłuższej przerwie (uśpiony komputer) porównanie nie mówi, kiedy pasmo się otworzyło.
    const MAX_GAP_MINUTES: i64 = 10;

    /// Prognoza na tę minutę już była.
    pub fn is_done(&self, minute: i64) -> bool {
        self.previous.as_ref().is_some_and(|p| p.minute == minute)
    }

    /// Pasma otwarte od poprzedniej minuty. Pierwsze dane, dane po przerwie, zmiana lokatora
    /// stacji albo źródła tylko ustalają punkt odniesienia.
    pub fn observe(
        &mut self,
        minute: i64,
        basis: WatchBasis,
        outlooks: &[BandOutlook],
    ) -> Vec<&'static str> {
        let bands: Vec<_> = outlooks
            .iter()
            .map(|o| (o.band, o.forecast.status))
            .collect();
        let comparable = self.previous.take().filter(|p| {
            p.basis == basis && (0..=Self::MAX_GAP_MINUTES).contains(&(minute - p.minute))
        });
        let opened = comparable.map_or_else(Vec::new, |previous| {
            let open = |(_, status): &(&str, BandOpeningStatus)| *status == BandOpeningStatus::Open;
            bands
                .iter()
                .filter(|now| open(now))
                .filter(|now| previous.bands.iter().any(|b| b.0 == now.0 && !open(b)))
                .map(|now| now.0)
                .collect()
        });
        self.previous = Some(Watched {
            minute,
            basis,
            bands,
        });
        opened
    }

    /// Brak aktualnych danych: następna prognoza zacznie porównanie od nowa.
    pub fn reset(&mut self) {
        self.previous = None;
    }
}

/// Stan pogody kosmicznej i prognoz propagacji.
#[derive(Debug)]
pub struct SolarState {
    /// Dane z NOAA i linia WWV z klastra; bez danych pola są puste.
    pub weather: Arc<SpaceWeather>,
    /// Zadanie pobierające dane z NOAA.
    pub feed: Option<NoaaFeed>,
    /// Stan pobierania z ostatniej wiadomości zadania.
    pub fetch: NoaaState,
    pub propagation_cache: Option<SolarCacheEntry>,
    pub propagation_history: PropagationHistory,
    pub band_watch: BandWatch,
    pub show_panel: bool,
    pub show_propagation_explain: bool,
}

impl Default for SolarState {
    fn default() -> Self {
        Self {
            weather: Arc::default(),
            feed: None,
            fetch: NoaaState::default(),
            propagation_cache: None,
            propagation_history: PropagationHistory::default(),
            band_watch: BandWatch::default(),
            show_panel: true,
            show_propagation_explain: false,
        }
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl SolarState {
    pub fn new() -> Self {
        Self::default()
    }

    /// SFI i Kp do obliczeń; `Err` mówi, czego brakuje. Bez obu prognozy nie są liczone.
    pub fn indices(&self) -> Result<Indices, MissingIndices> {
        self.weather.indices(now())
    }

    pub fn k_index_now(&self) -> Option<u8> {
        Some(self.weather.kp_now(now())?.value.index)
    }

    /// Dane z zadania NOAA; linia WWV z klastra zostaje.
    pub fn set_noaa(&mut self, state: NoaaState) {
        let wwv = self.weather.wwv;
        self.weather = Arc::clone(&state.weather);
        if wwv.is_some() {
            Arc::make_mut(&mut self.weather).wwv = wwv;
        }
        self.fetch = state;
    }

    pub fn set_wwv(&mut self, report: WwvReport) {
        Arc::make_mut(&mut self.weather).wwv = Some(report);
    }

    /// Skrót na pasek stanu; brak aktualnej wartości to kreska.
    pub fn status_bar_text(&self) -> String {
        let now = now();
        let flux = self.weather.flux_now(now);
        let kp = self.weather.kp_now(now);
        let flux = flux.map_or_else(|| "—".to_string(), |f| format!("{:.0}", f.value));
        let kp = kp.map_or_else(|| "—".to_string(), |k| k.value.index.to_string());
        format!("🌞 SFI {flux} | K {kp}")
    }

    pub fn with_propagation_history(propagation_history: PropagationHistory) -> Self {
        Self {
            propagation_history,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = SolarState::default();
        assert!(
            state.weather.is_empty(),
            "no invented values before a fetch"
        );
        assert_eq!(state.indices(), Err(MissingIndices::Both));
        assert_eq!(state.status_bar_text(), "🌞 SFI — | K —");
        assert!(!state.fetch.loading);
        assert!(state.fetch.error.is_none());
        assert!(state.feed.is_none());
        assert!(state.propagation_cache.is_none());
        assert!(state.show_panel);
        assert!(!state.show_propagation_explain);

        let new_state = SolarState::new();
        assert_eq!(new_state.show_panel, state.show_panel);
    }
}
