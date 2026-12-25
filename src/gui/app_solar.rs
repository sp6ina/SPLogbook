use super::SpLogApp;
use crate::cloud::noaa::{NOAA_URL, NoaaFeed, NoaaState};
use crate::core::geo::{Coordinates, locator_to_coordinates};
use crate::core::i18n::{Key, Msg, key};
use crate::core::propagation::{BandOutlook, band_outlooks};
use crate::core::space_weather::events::SpaceEvent;
use crate::core::space_weather::{Indices, MissingIndices};
use crate::gui::state::solar::SolarCacheKey;
use crate::media::sounds::{self, Chime};

impl SpLogApp {
    /// Prognozy pasm z QTH operatora (lokator aktywnego profilu): do korespondenta,
    /// jeśli w formularzu jest jego lokator, w przeciwnym razie do kontynentów.
    /// Bez aktualnego SFI i Kp albo bez lokatora operatora lista jest pusta, a powód podaje
    /// [`Self::forecast_gap`].
    pub fn solar_band_outlooks(&mut self) -> Vec<BandOutlook> {
        self.solar_band_outlooks_at(jiff::Timestamp::now().as_second())
    }

    pub(crate) fn solar_band_outlooks_at(&mut self, now: i64) -> Vec<BandOutlook> {
        let Ok(indices) = self.solar.weather.indices(now) else {
            return Vec::new();
        };
        let Ok(origin) = locator_to_coordinates(&self.config.station.gridsquare) else {
            return Vec::new();
        };
        let target = locator_to_coordinates(&self.entry.grid).ok();
        let key = SolarCacheKey {
            indices,
            minute: now.div_euclid(60),
            my_locator: self.config.station.gridsquare.trim().to_uppercase(),
            dx_locator: if target.is_some() {
                self.entry.grid.trim().to_uppercase()
            } else {
                String::new()
            },
        };
        if let Some((cached_key, cached)) = &self.solar.propagation_cache
            && *cached_key == key
        {
            return cached.clone();
        }
        let outlooks = outlooks_at(origin, target, indices, now);
        self.solar.propagation_cache = Some((key, outlooks.clone()));
        outlooks
    }

    /// Dlaczego nie ma prognozy pasm; `None`, gdy jest.
    pub(crate) fn forecast_gap(&self) -> Option<Key> {
        match self.solar.indices() {
            Err(MissingIndices::Flux) => Some(key::SOLAR_GAP_FLUX),
            Err(MissingIndices::Kp) => Some(key::SOLAR_GAP_KP),
            Err(MissingIndices::Both) => Some(key::SOLAR_GAP_BOTH),
            Ok(_) => locator_to_coordinates(&self.config.station.gridsquare)
                .is_err()
                .then_some(key::SOLAR_NEED_LOCATOR),
        }
    }

    /// Raz na minutę, także przy zamkniętym panelu: zapisuje prognozę do historii dokładności i
    /// ogłasza otwarcia pasm. Liczy zawsze w stronę kontynentów, więc wpisanie lokatora
    /// korespondenta niczego nie „otwiera”.
    pub(crate) fn watch_band_openings(&mut self, now: i64) {
        let minute = now.div_euclid(60);
        if self.solar.band_watch.is_done(minute) {
            return;
        }
        let locator = self.config.station.gridsquare.trim().to_uppercase();
        let (Ok(indices), Ok(origin)) = (
            self.solar.weather.indices(now),
            locator_to_coordinates(&locator),
        ) else {
            self.solar.band_watch.reset();
            return;
        };
        let outlooks = outlooks_at(origin, None, indices, now);
        let (hour, _) = utc_hour_and_day(now);
        for outlook in &outlooks {
            self.solar.propagation_history.record_forecast(
                outlook.band,
                hour,
                indices.sfi,
                indices.k_index,
                outlook.forecast.reliability_pct,
                outlook.forecast.status,
            );
        }
        let basis = (locator, indices.sources);
        let opened = self.solar.band_watch.observe(minute, basis, &outlooks);
        self.announce_band_openings(&opened);
    }

    /// Dźwięk i komunikat o otwarciu pasm, jeśli operator ich nie wyłączył, oraz hak wtyczek —
    /// zawsze.
    pub(crate) fn announce_band_openings(&mut self, bands: &[&str]) {
        if !bands.is_empty() && self.config.notifications.band_opening {
            sounds::play(Chime::BandOpened);
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Info,
                Msg::new(key::SOLAR_BAND_OPENED)
                    .arg("bands", bands.join(", "))
                    .text(self.gui.appearance.language),
            );
        }
        for band in bands {
            self.services.plugin_engine.run_on_band_opened(band);
        }
    }

    /// Prognozy pasm w postaci (pasmo, prognoza) dla asystenta operatora.
    pub fn solar_band_forecasts(
        &mut self,
    ) -> Vec<(&'static str, crate::core::propagation::PropagationForecast)> {
        self.solar_band_outlooks()
            .into_iter()
            .map(|o| (o.band, o.forecast))
            .collect()
    }

    /// Odświeża pozycję satelity i listę najbliższych przelotów (przybliżenie keplerowskie).
    /// Wywoływane co klatkę, ale przeliczane co najwyżej raz na minutę.
    pub fn refresh_satellite_tracking(&mut self) {
        let now = crate::cloud::scheduler::now_unix() as f64;
        let minute = (now / 60.0) as u64;
        if !self.satellites.needs_refresh(
            &self.satellites.selected_satellite,
            &self.config.station.gridsquare,
            minute,
        ) {
            return;
        }
        self.satellites.mark_refreshed(
            &self.satellites.selected_satellite.clone(),
            &self.config.station.gridsquare,
            minute,
        );

        let def = crate::core::satellite::default_satellites()
            .into_iter()
            .find(|d| d.name == self.satellites.selected_satellite);

        // Bez lokatora stacji nie ma obserwatora — przeloty liczone dla cudzego QTH
        // byłyby błędne.
        let Ok(coords) = locator_to_coordinates(&self.config.station.gridsquare) else {
            self.satellites.passes.clear();
            return;
        };
        let obs = crate::core::satellite::Observer {
            lat_deg: coords.latitude,
            lon_deg: coords.longitude,
        };

        if let Some(def) = def {
            self.satellites.passes =
                crate::core::satellite::predict_passes(&def, &obs, now, 10.0, 24.0);
            self.satellites.azimuth = crate::core::satellite::azimuth_deg(&def, &obs, now) as f32;
            self.satellites.elevation =
                crate::core::satellite::elevation_deg(&def, &obs, now) as f32;
            self.satellites.range_km = crate::core::satellite::range_km(&def, &obs, now) as f32;
            self.satellites.altitude_km = def.altitude_km as f32;
            self.satellites.downlink_mhz = def.downlink_mhz;
            self.satellites.uplink_mhz = def.uplink_mhz;
            self.satellites.rx_doppler_khz =
                crate::core::satellite::doppler_khz(&def, &obs, now, def.downlink_mhz) as f32;
            self.satellites.tx_doppler_khz =
                crate::core::satellite::doppler_khz(&def, &obs, now, def.uplink_mhz) as f32;
        } else {
            self.satellites.passes.clear();
        }
    }

    /// Faza zdarzeń w tle: dane z NOAA, powiadomienia o burzy i zaniku, otwarcia pasm. Klatka
    /// tylko odbiera gotowe wyniki; pobiera i czyta je zadanie w tle.
    pub(crate) fn poll_space_weather(&mut self) {
        let wanted = self.config.data_sources.noaa && self.feeds.is_online();
        if wanted != self.solar.feed.is_some() {
            self.solar.feed = None;
            self.solar.set_noaa(NoaaState::default());
            if wanted && let Some(fetcher) = self.feeds.fetcher() {
                let wake = self.runtime.repaint_waker();
                self.solar.feed = Some(NoaaFeed::spawn(fetcher, NOAA_URL, wake));
            }
        }
        if let Some(feed) = &mut self.solar.feed {
            let events: Vec<_> = feed.events().collect();
            if let Some(state) = feed.take_changed() {
                self.solar.set_noaa(state);
            }
            for event in events {
                self.announce_space_event(event);
            }
        }
        self.watch_band_openings(jiff::Timestamp::now().as_second());
    }

    /// Komunikat o burzy albo zaniku radiowym, jeżeli operator go nie wyłączył.
    pub(crate) fn announce_space_event(&mut self, event: SpaceEvent) {
        if !self.config.notifications.space_weather {
            return;
        }
        let lang = self.gui.appearance.language;
        let (scale, level) = match event {
            SpaceEvent::Storm(level) => ('G', level),
            SpaceEvent::Blackout(level) => ('R', level),
        };
        let text = crate::gui::solar_panel::scale_text(scale, level, lang);
        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Warning,
            format!("NOAA {scale}{level}: {text}"),
        );
    }
}

pub(super) fn utc_hour_and_day(now: i64) -> (f64, u32) {
    let now = jiff::Timestamp::from_second(now).unwrap_or_default();
    let utc = jiff::tz::TimeZone::UTC.to_datetime(now);
    let hour = f64::from(utc.hour()) + f64::from(utc.minute()) / 60.0;
    (hour, utc.day_of_year() as u32)
}

fn outlooks_at(
    origin: Coordinates,
    target: Option<Coordinates>,
    indices: Indices,
    now: i64,
) -> Vec<BandOutlook> {
    let (hour, day) = utc_hour_and_day(now);
    band_outlooks(origin, target, indices.sfi, indices.k_index, hour, day)
}
