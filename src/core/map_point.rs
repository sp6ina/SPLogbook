// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wskazany punkt mapy: lokator, kraj i oświetlenie.

use crate::core::geo::{
    Coordinates, SolarPosition, calculate_distance_km, calculate_solar_position,
    coordinates_to_locator,
};
use crate::core::map_projection::wrap_lon;

/// Dalej od środka kraju program nie zgaduje.
const COUNTRY_MAX_KM: f64 = 500.0;
/// Najbliższe kraje są podpowiedzią tylko do tej odległości.
const NEARBY_MAX_KM: f64 = 1500.0;

/// Dzień, zmierzch albo noc w danym miejscu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    Day,
    Twilight,
    Night,
}

impl From<SolarPosition> for Light {
    fn from(sun: SolarPosition) -> Self {
        if sun.is_grayline {
            Self::Twilight
        } else if sun.elevation > 0.0 {
            Self::Day
        } else {
            Self::Night
        }
    }
}

/// Miejsce, nad którym Słońce stoi w zenicie. Liczone z tego samego wzoru co wysokość Słońca
/// w punkcie, więc cień na mapie zgadza się z opisem punktu.
#[must_use]
pub fn subsolar_point(day_of_year: u32, utc_hours: f64) -> Coordinates {
    let sun = calculate_solar_position(Coordinates::new(0.0, 0.0), day_of_year, utc_hours);
    Coordinates::new(sun.declination, wrap_lon(-sun.gha))
}

/// Kraj w pobliżu punktu. Program zna tylko środki krajów z plików krajów, a nie granice, więc
/// to zawsze przybliżenie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountryGuess {
    /// Jeden kraj jest wyraźnie bliżej niż pozostałe.
    About(String),
    /// Nie wiadomo który; najbliższe środki krajów, najwyżej dwa.
    Unknown(Vec<String>),
    /// Program nie ma plików krajów.
    NoData,
}

/// Kraj punktu według środków krajów `places`.
#[must_use]
pub fn guess_country(at: Coordinates, places: &[(String, Coordinates)]) -> CountryGuess {
    if places.is_empty() {
        return CountryGuess::NoData;
    }
    let mut near: Vec<(f64, &str)> = (places.iter())
        .map(|(name, place)| (calculate_distance_km(at, *place), name.as_str()))
        .filter(|(km, _)| *km <= NEARBY_MAX_KM)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    match near.as_slice() {
        [(km, name)] if *km <= COUNTRY_MAX_KM => CountryGuess::About((*name).to_string()),
        [(km, name), (next, _), ..] if *km <= COUNTRY_MAX_KM && km * 2.0 <= *next => {
            CountryGuess::About((*name).to_string())
        }
        near => {
            let names = near.iter().take(2).map(|(_, name)| (*name).to_string());
            CountryGuess::Unknown(names.collect())
        }
    }
}

/// Lokator sześcioznakowy; pusty poza zakresem.
#[must_use]
pub fn locator_text(at: Coordinates) -> String {
    coordinates_to_locator(at, 6).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Vec<(String, Coordinates)> {
        let place = |name: &str, lat, lon| (name.to_string(), Coordinates::new(lat, lon));
        vec![
            place("Poland", 52.28, 18.67),
            place("Czech Republic", 50.0, 16.0),
            place("Azores", 38.7, -27.23),
            place("Australia", -23.7, 132.33),
        ]
    }

    #[test]
    fn v160_3b_a_country_is_only_guessed_when_one_is_clearly_closest() {
        let guess = |lat, lon| guess_country(Coordinates::new(lat, lon), &places());
        assert_eq!(guess(52.5, 19.0), CountryGuess::About("Poland".into()));
        // Wrocław leży bliżej środka Czech niż Polski: bez granic program tego nie rozstrzyga.
        let both = vec!["Czech Republic".to_string(), "Poland".to_string()];
        assert_eq!(guess(51.1, 17.0), CountryGuess::Unknown(both));
        assert_eq!(guess(39.0, -28.0), CountryGuess::About("Azores".into()));
        let far = vec!["Australia".to_string()];
        assert_eq!(guess(-33.9, 138.0), CountryGuess::Unknown(far));
        assert_eq!(guess(0.0, -140.0), CountryGuess::Unknown(Vec::new()));
        assert_eq!(
            guess_country(Coordinates::new(52.0, 19.0), &[]),
            CountryGuess::NoData
        );
    }

    /// Pod Słońcem jest dzień, po drugiej stronie noc, a 90° dalej zmierzch.
    #[test]
    fn v160_3b_the_light_at_a_point_agrees_with_the_place_of_the_sun() {
        use crate::core::map_projection::destination;
        for (day, hours) in [(80, 12.0), (172, 3.5), (355, 21.25)] {
            let sun = subsolar_point(day, hours);
            assert!((-180.0..=180.0).contains(&sun.longitude));
            let light = |at| Light::from(calculate_solar_position(at, day, hours));
            assert_eq!(light(sun), Light::Day);
            for bearing in [0.0, 77.0, 200.0] {
                let at = |degrees: f64| destination(sun, bearing, degrees * 111.194_93);
                assert_eq!(light(at(88.0)), Light::Day, "{day} {hours} {bearing}");
                assert_eq!(light(at(95.0)), Light::Twilight, "{day} {hours} {bearing}");
                assert_eq!(light(at(104.0)), Light::Night, "{day} {hours} {bearing}");
            }
        }
    }
}
