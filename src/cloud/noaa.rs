// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pogoda kosmiczna z NOAA SWPC (`v1.6.0` #3, `3A`): publiczne pliki, bez klucza.
//!
//! Zapytania nie zawierają znaku ani lokatora. Pobieranie i odczyt działają w zadaniu w tle;
//! ekran dostaje gotowy [`SpaceWeather`]. Ostatnie dobre odpowiedzi leżą w katalogu danych, więc
//! po uruchomieniu są od razu, z własnym czasem pomiaru.

use crate::core::feed::{FeedError, FeedFetcher, FeedOutcome, FeedRequest, FeedSpec, Parsed};
use crate::core::space_weather::events::{EventWatch, SpaceEvent};
use crate::core::space_weather::{SpaceWeather, parse};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, watch};

pub const NOAA_URL: &str = "https://services.swpc.noaa.gov";

const QUARTER: u64 = 15 * 60;
const THREE_HOURS: u64 = 3 * 3600;
/// Największa odpowiedź: najdłuższy z plików ma ok. 30 KB.
const LIMIT: usize = 512 * 1024;
/// Trwające zdarzenia, obok kopii odpowiedzi.
const EVENTS_FILE: &str = "noaa_events.json";
/// Najdłuższy sen zadania: po uśpieniu komputera zegar programu stoi, więc sprawdza częściej.
const MAX_SLEEP_SECS: u64 = 60;

const fn spec(id: &'static str, min_interval_secs: u64, jitter_secs: u64) -> FeedSpec {
    FeedSpec {
        id,
        service: "noaa",
        min_interval_secs,
        jitter_secs,
        max_backoff_secs: 3 * 3600,
    }
}

/// Plik NOAA, który program czyta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoaaFile {
    Flux,
    KpNow,
    KpPeriods,
    Scales,
    Xray,
    DailySolar,
    DailyGeomagnetic,
}

impl NoaaFile {
    pub const ALL: [Self; 7] = [
        Self::KpNow,
        Self::Flux,
        Self::Scales,
        Self::Xray,
        Self::KpPeriods,
        Self::DailySolar,
        Self::DailyGeomagnetic,
    ];

    pub const fn path(self) -> &'static str {
        match self {
            Self::Flux => "/products/summary/10cm-flux.json",
            Self::KpNow => "/json/planetary_k_index_1m.json",
            Self::KpPeriods => "/products/noaa-planetary-k-index-forecast.json",
            Self::Scales => "/products/noaa-scales.json",
            Self::Xray => "/json/goes/primary/xray-flares-latest.json",
            Self::DailySolar => "/text/daily-solar-indices.txt",
            Self::DailyGeomagnetic => "/text/daily-geomagnetic-indices.txt",
        }
    }

    pub const fn spec(self) -> FeedSpec {
        match self {
            Self::Flux => spec("noaa_flux", QUARTER, 120),
            Self::KpNow => spec("noaa_kp_now", QUARTER, 120),
            Self::KpPeriods => spec("noaa_kp_periods", QUARTER, 120),
            Self::Scales => spec("noaa_scales", QUARTER, 120),
            Self::Xray => spec("noaa_xray", QUARTER, 120),
            Self::DailySolar => spec("noaa_daily_solar", THREE_HOURS, 600),
            Self::DailyGeomagnetic => spec("noaa_daily_geomagnetic", THREE_HOURS, 600),
        }
    }

    /// Odczytuje treść pliku; wynik wpisuje do danych dopiero [`Update::apply`].
    fn parse(self, body: &[u8]) -> Result<Update, FeedError> {
        let (update, skipped) = match self {
            Self::Flux => (Update::Flux(parse::flux(body)?), 0),
            Self::KpNow => {
                let Parsed { value, skipped } = parse::kp_now(body)?;
                (Update::KpNow(value), skipped)
            }
            Self::KpPeriods => {
                let Parsed { value, skipped } = parse::kp_periods(body)?;
                (Update::KpPeriods(value), skipped)
            }
            Self::Scales => (Update::Scales(parse::scales(body)?), 0),
            Self::Xray => (Update::Xray(parse::xray(body)?), 0),
            Self::DailySolar => {
                let Parsed { value, skipped } = parse::daily_solar(body)?;
                (Update::DailySolar(value), skipped)
            }
            Self::DailyGeomagnetic => {
                let Parsed { value, skipped } = parse::daily_geomagnetic(body)?;
                (Update::DailyGeomagnetic(value), skipped)
            }
        };
        if skipped > 0 {
            log::warn!("NOAA {}: {skipped} unreadable entries skipped", self.path());
        }
        Ok(update)
    }
}

/// Odczytana treść jednego pliku.
enum Update {
    Flux(crate::core::space_weather::Reading<f64>),
    KpNow(crate::core::space_weather::Reading<crate::core::space_weather::Kp>),
    KpPeriods(Vec<crate::core::space_weather::KpPeriod>),
    Scales(parse::ScalesReport),
    Xray(parse::XrayReport),
    DailySolar(Vec<crate::core::space_weather::DailySolar>),
    DailyGeomagnetic(Vec<crate::core::space_weather::DailyGeomagnetic>),
}

impl Update {
    fn apply(self, weather: &mut SpaceWeather) {
        match self {
            Self::Flux(value) => weather.flux = Some(value),
            Self::KpNow(value) => weather.kp = Some(value),
            Self::KpPeriods(value) => weather.kp_periods = value,
            Self::Scales(value) => {
                weather.scales = Some(value.now);
                weather.scales_forecast = value.forecast;
            }
            Self::Xray(value) => {
                weather.xray = Some(value.now);
                weather.flare = value.flare;
            }
            Self::DailySolar(value) => weather.daily_solar = value,
            Self::DailyGeomagnetic(value) => weather.daily_geomagnetic = value,
        }
    }
}

/// Stan pobierania widoczny na ekranie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoaaState {
    /// Dane z NOAA (bez linii WWV z klastra).
    pub weather: Arc<SpaceWeather>,
    pub loading: bool,
    /// Ostatni błąd; znika, gdy każdy plik został pobrany.
    pub error: Option<FeedError>,
    /// Kiedy wolno wysłać następne zapytanie (czas UNIX).
    pub next_query: Option<i64>,
}

/// Zadanie pobierające pliki NOAA. Upuszczenie je zatrzymuje.
#[derive(Debug)]
pub struct NoaaFeed {
    state: watch::Receiver<NoaaState>,
    events: std::sync::mpsc::Receiver<SpaceEvent>,
    check: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl NoaaFeed {
    /// Uruchamia pobieranie z `base` (w programie [`NOAA_URL`]); `wake` odświeża ekran.
    pub fn spawn(
        fetcher: FeedFetcher,
        base: &str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (publish, state) = watch::channel(NoaaState::default());
        let (report, events) = std::sync::mpsc::channel();
        let check = Arc::new(Notify::new());
        let base = base.to_string();
        let asked = Arc::clone(&check);
        let task = tokio::spawn(async move {
            let mut worker = Worker::new(fetcher, base);
            worker.load_cached();
            loop {
                if publish.send(worker.state.clone()).is_err() {
                    return;
                }
                wake();
                let wait = worker
                    .round(|state| {
                        let _ = publish.send(state.clone());
                        wake();
                    })
                    .await;
                for event in worker.new_events() {
                    let _ = report.send(event);
                }
                let _ = publish.send(worker.state.clone());
                wake();
                tokio::select! {
                    () = asked.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(wait.clamp(1, MAX_SLEEP_SECS))) => {}
                }
            }
        });
        Self {
            state,
            events,
            check,
            task,
        }
    }

    /// Burze i zaniki radiowe, które się zaczęły; każde zdarzenie wychodzi raz.
    pub fn events(&self) -> impl Iterator<Item = SpaceEvent> + '_ {
        self.events.try_iter()
    }

    /// Nowy stan od poprzedniego wywołania; klatka tylko porównuje licznik.
    pub fn take_changed(&mut self) -> Option<NoaaState> {
        self.state
            .has_changed()
            .unwrap_or(false)
            .then(|| self.state.borrow_and_update().clone())
    }

    /// Prosi o sprawdzenie, czy wolno już pytać; ogranicznik i tak decyduje.
    pub fn check_now(&self) {
        self.check.notify_one();
    }
}

impl Drop for NoaaFeed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Worker {
    fetcher: FeedFetcher,
    base: String,
    state: NoaaState,
    errors: [Option<FeedError>; NoaaFile::ALL.len()],
    watch: EventWatch,
}

impl Worker {
    fn new(fetcher: FeedFetcher, base: String) -> Self {
        Self {
            fetcher,
            base,
            state: NoaaState::default(),
            errors: Default::default(),
            watch: EventWatch::default(),
        }
    }

    fn load_cached(&mut self) {
        let mut weather = SpaceWeather::default();
        for file in NoaaFile::ALL {
            if let Some(update) = self
                .fetcher
                .cached(&file.spec(), LIMIT, |body| file.parse(body))
            {
                update.apply(&mut weather);
            }
        }
        self.state.weather = Arc::new(weather);
        let saved = self.fetcher.file(EVENTS_FILE);
        if let Some(bytes) = saved.and_then(|path| std::fs::read(path).ok()) {
            self.watch = serde_json::from_slice(&bytes).unwrap_or_default();
        }
    }

    /// Zdarzenia zaczęte w ostatnich danych. Stan trafia na dysk przed powiadomieniem, więc
    /// ponowne uruchomienie go nie powtórzy.
    fn new_events(&mut self) -> Vec<SpaceEvent> {
        let before = self.watch;
        let now = self.fetcher.clock.now().unix;
        let events = self.watch.update(&self.state.weather, now);
        if self.watch != before
            && let Some(path) = self.fetcher.file(EVENTS_FILE)
        {
            let saved = serde_json::to_vec(&self.watch)
                .map_err(std::io::Error::other)
                .and_then(|bytes| crate::core::feed::write_replacing(&path, &bytes));
            if let Err(e) = saved {
                log::warn!("Cannot save the space weather events: {e}");
            }
        }
        events
    }

    /// Pobiera wszystkie pliki, o które wolno już pytać; zwraca sekundy do następnego.
    async fn round(&mut self, loading: impl Fn(&NoaaState)) -> u64 {
        let mut next = u64::MAX;
        for (index, file) in NoaaFile::ALL.into_iter().enumerate() {
            let spec = file.spec();
            let url = format!("{}{}", self.base, file.path());
            let request = FeedRequest {
                spec: &spec,
                interval_secs: 0,
                url: &url,
                accept: "application/json, text/plain",
                limit: LIMIT,
                keep_copy: true,
            };
            let now = self.fetcher.clock.now();
            let due = self.fetcher.gate.status(&spec, 0, now).wait_secs == 0;
            if due && !self.state.loading {
                self.state.loading = true;
                loading(&self.state);
            }
            match self.fetcher.fetch(&request, |body| file.parse(body)).await {
                FeedOutcome::Fresh(update) => {
                    update.apply(Arc::make_mut(&mut self.state.weather));
                    self.errors[index] = None;
                }
                FeedOutcome::Unchanged => self.errors[index] = None,
                FeedOutcome::Failed(error) => {
                    log::warn!("NOAA {} not read: {error}", file.path());
                    self.errors[index] = Some(error);
                }
                FeedOutcome::NotDue { .. } => {}
            }
            let now = self.fetcher.clock.now();
            next = next.min(self.fetcher.gate.status(&spec, 0, now).wait_secs);
        }
        self.state.loading = false;
        self.state.error = self.errors.iter().flatten().next().cloned();
        let now = self.fetcher.clock.now().unix;
        self.state.next_query = Some(now + i64::try_from(next).unwrap_or(0));
        next
    }
}

#[cfg(test)]
#[path = "noaa_tests.rs"]
mod tests;
