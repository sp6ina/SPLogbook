// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spis serwisów, z którymi program łączy się w tle (`v1.6.0` #3, `3A`).
//!
//! Strażnik w `tests/architecture_guard.rs` pilnuje, że każdy adres w kodzie jest tutaj albo na
//! jawnej liście wyjątków, więc nowe źródło nie może działać po cichu.

use crate::core::station::AppConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataSource {
    Noaa,
    Wwff,
    Pota,
    PskReception,
    PskSending,
    /// Zgłoszenia skimmerów przychodzą połączeniem z klastrem, bez osobnych zapytań.
    Rbn,
    /// Wyłączone do czasu zgody serwisu; program nie zna jego adresu.
    Sota,
}

impl DataSource {
    pub const ALL: [Self; 7] = [
        Self::Noaa,
        Self::Wwff,
        Self::Pota,
        Self::PskReception,
        Self::PskSending,
        Self::Rbn,
        Self::Sota,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Noaa => "NOAA SWPC",
            Self::Wwff => "WWFF",
            Self::Pota => "POTA",
            Self::PskReception | Self::PskSending => "PSK Reporter",
            Self::Rbn => "RBN",
            Self::Sota => "SOTA",
        }
    }

    /// Adresy, z którymi łączy się źródło. Węzeł klastra wybiera operator.
    #[must_use]
    pub const fn hosts(self) -> &'static [&'static str] {
        match self {
            Self::Noaa => &["services.swpc.noaa.gov"],
            Self::Wwff => &["spots.wwff.co"],
            Self::Pota => &["api.pota.app"],
            Self::PskReception => &["retrieve.pskreporter.info"],
            Self::PskSending => &["report.pskreporter.info", "pskreporter.info"],
            Self::Rbn | Self::Sota => &[],
        }
    }

    /// Czy operator włączył źródło. O klastrze decyduje połączenie, a nie ustawienie.
    #[must_use]
    pub fn is_on(self, config: &AppConfig) -> bool {
        match self {
            Self::Noaa => config.data_sources.noaa,
            Self::Wwff => config.cluster_spots.wwff_spots,
            Self::Pota => config.cluster_spots.pota_spots,
            Self::PskReception => config.data_sources.psk_reception,
            Self::PskSending => config.data_sources.psk_send.enabled,
            Self::Rbn | Self::Sota => false,
        }
    }

    /// Przełącznik zapytań. `None`: wysyłanie QSO wymaga podglądu i zgody w swojej zakładce,
    /// a RBN i SOTA nie mają zapytań.
    pub fn switch(self, config: &mut AppConfig) -> Option<&mut bool> {
        Some(match self {
            Self::Noaa => &mut config.data_sources.noaa,
            Self::Wwff => &mut config.cluster_spots.wwff_spots,
            Self::Pota => &mut config.cluster_spots.pota_spots,
            Self::PskReception => &mut config.data_sources.psk_reception,
            Self::PskSending | Self::Rbn | Self::Sota => return None,
        })
    }
}

/// Serwisy, z którymi program łączy się tylko na polecenie operatora albo przy własnym
/// przełączniku, więc nie ma ich w oknie „Źródła danych”. Nowy adres w kodzie trzeba
/// dopisać tutaj z powodem albo do [`DataSource::hosts`].
pub const OTHER_ADDRESSES: [(&str, &str); 22] = [
    // Sprawdzenie znaku wpisanego przez operatora.
    ("callook.info", "callbook lookup of a typed callsign"),
    ("www.hamqth.com", "callbook lookup and log upload"),
    ("xmldata.qrz.com", "callbook lookup"),
    // Dzienniki i potwierdzenia: przycisk operatora albo własny przełącznik wysyłania po QSO.
    ("logbook.qrz.com", "log upload"),
    (
        "clublog.org",
        "log upload, QSO found in other logs and card requests",
    ),
    ("robot.hrdlog.net", "log upload"),
    ("www.hrdlog.net", "web page of the log, opened on request"),
    (
        "www.eqsl.cc",
        "log upload, QSL download and the eQSL AG list",
    ),
    ("lotw.arrl.org", "QSL download and the list of LoTW users"),
    ("cloudlog.twojadomena.pl", "example of an address in a hint"),
    // Pobrania na kliknięcie.
    ("db1.wspr.live", "WSPR monitor, on a click"),
    ("www.country-files.com", "reference data, on a click"),
    ("www.supercheckpartial.com", "reference data, on a click"),
    ("api.github.com", "check for a new version, on a click"),
    ("raw.githubusercontent.com", "list of plugins, on a click"),
    // Strony otwierane w przeglądarce.
    (
        "github.com",
        "opened in the browser; release files, on a click",
    ),
    ("buycoffee.to", "opened in the browser"),
    ("www.contestcalendar.com", "opened in the browser"),
    ("www.ng3k.com", "opened in the browser"),
    ("www.qrz.com", "opened in the browser"),
    // Ten komputer i sieć lokalna.
    ("0.0.0.0", "local socket"),
    ("255.255.255.255", "Wake-on-LAN in the local network"),
];

/// Wyłącza wszystkie zapytania w tle i wysyłanie. Pozostałe ustawienia źródeł zostają.
pub fn turn_off_all(config: &mut AppConfig) {
    for source in DataSource::ALL {
        if let Some(switch) = source.switch(config) {
            *switch = false;
        }
    }
    config.data_sources.psk_send.enabled = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_3a_one_command_turns_every_background_query_off() {
        let mut config = AppConfig::default();
        for source in DataSource::ALL {
            if let Some(switch) = source.switch(&mut config) {
                *switch = true;
                assert!(source.is_on(&config), "{source:?}");
            }
        }
        config.data_sources.psk_send.enabled = true;
        config.data_sources.psk_send.rtty = true;
        config.cluster_spots.award_poll_secs = 300;
        let mut expected = config.clone();
        turn_off_all(&mut config);
        for source in DataSource::ALL {
            assert!(!source.is_on(&config), "{source:?}");
        }
        assert!(!config.cluster_spots.award_spot_config().is_enabled());
        // Zmieniają się tylko przełączniki.
        expected.data_sources = crate::core::station::DataSourceSettings {
            noaa: false,
            psk_reception: false,
            ..expected.data_sources
        };
        expected.data_sources.psk_send.enabled = false;
        expected.cluster_spots.wwff_spots = false;
        expected.cluster_spots.pota_spots = false;
        assert_eq!(config.data_sources, expected.data_sources);
        assert_eq!(config.cluster_spots, expected.cluster_spots);
    }

    /// Domyślnie wychodzi tylko zapytanie bez danych operatora.
    #[test]
    fn v160_3a_only_the_anonymous_source_is_on_by_default() {
        let config = AppConfig::default();
        let on = DataSource::ALL.into_iter().filter(|s| s.is_on(&config));
        assert_eq!(on.collect::<Vec<_>>(), [DataSource::Noaa]);
    }
}
