// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan źródeł danych w tle: jedno miejsce, w którym widać, co program pobiera i wysyła.

use crate::cloud::noaa::NoaaFile;
use crate::cloud::psk_reporter::{PSK_QUERY, PSK_REPORT};
use crate::cluster::award_spots::AwardFeed;
use crate::core::data_sources::{DataSource, turn_off_all};
use crate::core::feed::FeedStatus;
use crate::gui::app::SpLogApp;

/// Co wiersz okna mówi o źródle.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SourceState {
    pub on: bool,
    pub last_success: Option<i64>,
    /// Za ile sekund następne zapytanie; `None` = źródło nie pyta.
    pub next_secs: Option<u64>,
    /// Powód zrozumiały dla operatora.
    pub error: Option<String>,
}

impl SpLogApp {
    pub(crate) fn source_state(&self, source: DataSource) -> SourceState {
        let config = &self.config;
        let on = source.is_on(config);
        let awards = config.cluster_spots.award_spot_config();
        let now = self.feeds.clock.now();
        let status = |spec, interval| self.feeds.gate.status(&spec, interval, now);
        let award = |feed: AwardFeed| status(feed.spec(), feed.interval_secs(awards));
        let feeds: Vec<FeedStatus> = match source {
            DataSource::Noaa => (NoaaFile::ALL.iter())
                .map(|file| status(file.spec(), 0))
                .collect(),
            DataSource::Wwff => vec![award(AwardFeed::WwffSpots), award(AwardFeed::WwffAgendas)],
            DataSource::Pota => vec![award(AwardFeed::PotaSpots)],
            DataSource::PskReception => vec![status(PSK_QUERY, 0)],
            DataSource::PskSending => vec![status(PSK_REPORT, 0)],
            DataSource::Rbn => return self.skimmer_state(),
            DataSource::Sota => Vec::new(),
        };
        let lang = self.gui.appearance.language;
        let error = feeds.iter().find_map(|feed| feed.last_error.as_ref());
        SourceState {
            on,
            last_success: feeds.iter().filter_map(|feed| feed.last_success).max(),
            next_secs: feeds.iter().map(|feed| feed.wait_secs).min().filter(|_| on),
            error: error.map(|error| error.msg().text(lang)),
        }
    }

    /// Skimmery przysyła węzeł klastra: źródło działa, gdy trwa połączenie.
    fn skimmer_state(&self) -> SourceState {
        SourceState {
            on: self.cluster.connected,
            last_success: self.hearing.last_skimmer,
            next_secs: None,
            error: None,
        }
    }

    pub(crate) fn turn_off_background_queries(&mut self) {
        turn_off_all(&mut self.config);
        self.save_station_config();
        self.poll_hearing();
        self.poll_psk_sending();
        self.poll_space_weather();
    }
}
