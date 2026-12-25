// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kwadraty czteroznakowe (`JO81`) zrobione w dzienniku na każdym paśmie (`v1.6.0` #4, `4A`).
//! Część migawki [`super::spot_need::NeedSnapshot`]: wczytywana w tle razem z nią i zmieniana
//! przyrostowo, więc pytanie o kwadrat nie czyta dziennika.

use super::awards::views::SlotStatus;
use super::awards::{Counters, Sponsor};
use super::geo::Coordinates;
use super::qso::QsoRecord;
use super::spot_need::SnapshotMismatch;
use std::collections::HashMap;

/// Kwadrat czteroznakowy jako liczba 0–32399: `AA00` to 0, `RR99` to 32399.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Square(u16);

impl Square {
    /// Kwadrat z początku lokatora; `None`, gdy to nie lokator. `RR73` to pożegnanie, a nie
    /// kwadrat na biegunie, więc nigdy nie jest lokatorem.
    #[must_use]
    pub fn of(locator: &str) -> Option<Self> {
        let bytes = locator.trim().as_bytes().get(..4)?;
        let letter = |b: u8| match b.to_ascii_uppercase() {
            b @ b'A'..=b'R' => Some(u16::from(b - b'A')),
            _ => None,
        };
        let digit = |b: u8| b.is_ascii_digit().then(|| u16::from(b - b'0'));
        let (a, b) = (letter(bytes[0])?, letter(bytes[1])?);
        let (c, d) = (digit(bytes[2])?, digit(bytes[3])?);
        let square = Self(((a * 18 + b) * 10 + c) * 10 + d);
        (square.name() != "RR73").then_some(square)
    }

    /// Kwadrat, w którym leży punkt.
    #[must_use]
    pub fn at(point: Coordinates) -> Option<Self> {
        if !point.latitude.is_finite() || !point.longitude.is_finite() {
            return None;
        }
        let steps = |degrees: f64, last: f64| degrees.floor().clamp(0.0, last) as u16;
        let latitude = steps(point.latitude + 90.0, 179.0);
        let longitude = steps(point.longitude / 2.0 + 90.0, 179.0);
        let field = longitude / 10 * 18 + latitude / 10;
        Some(Self((field * 10 + longitude % 10) * 10 + latitude % 10))
    }

    #[must_use]
    pub fn name(self) -> String {
        let letter = |n: u16| char::from(b'A' + n as u8);
        let field = self.0 / 100;
        let (a, b) = (letter(field / 18), letter(field % 18));
        format!("{a}{b}{:02}", self.0 % 100)
    }

    /// Pole dwuznakowe (`JO`), w którym leży kwadrat.
    #[must_use]
    pub fn field(self) -> String {
        self.name()[..2].to_string()
    }

    /// Południowo-zachodni róg: szerokość i długość geograficzna w stopniach.
    #[must_use]
    pub fn corner(self) -> (f64, f64) {
        let field = self.0 / 100;
        let longitude = field / 18 * 20 + self.0 % 100 / 10 * 2;
        let latitude = field % 18 * 10 + self.0 % 10;
        (f64::from(latitude) - 90.0, f64::from(longitude) - 180.0)
    }
}

/// Liczniki QSO na pasmo i kwadrat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkedSquares {
    bands: HashMap<String, HashMap<Square, Counters>>,
}

fn band_key(band: &str) -> String {
    band.trim().to_ascii_lowercase()
}

/// Licznik jednego rekordu, jak triggery `agg_slot_*`: potwierdza dokładnie `Y`.
#[must_use]
pub fn counters_of(q: &QsoRecord) -> Counters {
    Counters {
        worked: 1,
        paper: u32::from(q.qsl_rcvd == "Y"),
        lotw: u32::from(q.lotw_qsl_rcvd == "Y"),
        eqsl: u32::from(q.eqsl_qsl_rcvd == "Y"),
    }
}

impl WorkedSquares {
    /// Dopisuje QSO; lokator, którego nie da się odczytać, nic nie zmienia.
    pub fn add(&mut self, band: &str, locator: &str, counters: Counters) {
        let Some(square) = Square::of(locator) else {
            return;
        };
        // Pasmo jest zwykle zapisane tak samo: bez kopii tekstu przy wczytywaniu dziennika.
        let squares = match self.bands.get_mut(band) {
            Some(squares) => squares,
            None => self.bands.entry(band_key(band)).or_default(),
        };
        let known = squares.entry(square).or_default();
        known.worked += counters.worked;
        known.paper += counters.paper;
        known.lotw += counters.lotw;
        known.eqsl += counters.eqsl;
    }

    /// Cofa [`Self::add`].
    pub fn remove(
        &mut self,
        band: &str,
        locator: &str,
        counters: Counters,
    ) -> Result<(), SnapshotMismatch> {
        let Some(square) = Square::of(locator) else {
            return Ok(());
        };
        let band = band_key(band);
        let squares = self.bands.get_mut(&band).ok_or(SnapshotMismatch)?;
        let known = squares.get_mut(&square).ok_or(SnapshotMismatch)?;
        let less = |a: u32, b: u32| a.checked_sub(b).ok_or(SnapshotMismatch);
        *known = Counters {
            worked: less(known.worked, counters.worked)?,
            paper: less(known.paper, counters.paper)?,
            lotw: less(known.lotw, counters.lotw)?,
            eqsl: less(known.eqsl, counters.eqsl)?,
        };
        if known.worked == 0 {
            squares.remove(&square);
        }
        if squares.is_empty() {
            self.bands.remove(&band);
        }
        Ok(())
    }

    /// Stan kwadratu na paśmie według wybranych potwierdzeń.
    #[must_use]
    pub fn status(&self, band: &str, square: Square, sponsor: Sponsor) -> SlotStatus {
        let counters = self
            .bands
            .get(&band_key(band))
            .and_then(|squares| squares.get(&square));
        SlotStatus::of(&counters.copied().unwrap_or_default(), sponsor)
    }

    /// Kwadraty zrobione na paśmie.
    pub fn on_band(
        &self,
        band: &str,
        sponsor: Sponsor,
    ) -> impl Iterator<Item = (Square, SlotStatus)> + '_ {
        let squares = self.bands.get(&band_key(band));
        squares
            .into_iter()
            .flatten()
            .map(move |(square, counters)| (*square, SlotStatus::of(counters, sponsor)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Counters = Counters {
        worked: 1,
        paper: 0,
        lotw: 0,
        eqsl: 0,
    };

    #[test]
    fn a_point_lies_in_the_square_with_that_corner() {
        for name in ["AA00", "JO81", "KO00", "PM95", "RR99", "FN31"] {
            let square = Square::of(name).unwrap();
            let (latitude, longitude) = square.corner();
            for (up, right) in [(0.0, 0.0), (0.5, 1.0), (0.99, 1.99)] {
                let point = Coordinates::new(latitude + up, longitude + right);
                assert_eq!(Square::at(point), Some(square), "{name}");
            }
        }
        let edge = Coordinates::new(90.0, 180.0);
        assert_eq!(Square::at(edge).unwrap().name(), "RR99");
        assert_eq!(Square::at(Coordinates::new(f64::NAN, 0.0)), None);
    }

    #[test]
    fn a_square_is_read_only_from_a_real_locator() {
        for (locator, name) in [
            ("JO81wa", Some("JO81")),
            (" aa00 ", Some("AA00")),
            ("RR99", Some("RR99")),
            ("RR73", None),
            ("rr73", None),
            ("SP6I", None),
            ("JO8", None),
            ("JÓ81", None),
            ("", None),
        ] {
            let read = Square::of(locator).map(Square::name);
            assert_eq!(read.as_deref(), name, "{locator}");
        }
        let square = Square::of("JO81").unwrap();
        assert_eq!(
            (square.corner(), square.field().as_str()),
            ((51.0, 16.0), "JO")
        );
        assert_eq!(Square::of("AA00").unwrap().corner(), (-90.0, -180.0));
    }

    #[test]
    fn squares_are_counted_per_band_and_taken_back() {
        let jo81 = Square::of("JO81").unwrap();
        let mut squares = WorkedSquares::default();
        squares.add("20m", "JO81WA", ONE);
        squares.add("20M", "jo81", Counters { lotw: 1, ..ONE });
        squares.add("20m", "RR73", ONE);
        squares.add("20m", "", ONE);
        let status = |squares: &WorkedSquares, band| squares.status(band, jo81, Sponsor::ArrlCq);
        assert_eq!(status(&squares, "20m"), SlotStatus::Confirmed);
        assert_eq!(status(&squares, "40m"), SlotStatus::Needed);
        assert_eq!(squares.on_band("20m", Sponsor::ArrlCq).count(), 1);
        squares
            .remove("20m", "JO81", Counters { lotw: 1, ..ONE })
            .unwrap();
        assert_eq!(status(&squares, "20m"), SlotStatus::Worked);
        squares.remove("20m", "JO81WA", ONE).unwrap();
        assert_eq!(squares, WorkedSquares::default(), "nothing is left behind");
        assert!(squares.remove("20m", "JO81", ONE).is_err());
        assert!(squares.remove("20m", "bad", ONE).is_ok());
    }
}
