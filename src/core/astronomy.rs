// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Precyzyjny kalkulator astronomiczny pozycji Księżyca i Słońca dla łączności EME (Earth-Moon-Earth)

#[derive(Debug, Clone, PartialEq)]
pub struct CelestialPosition {
    pub azimuth_deg: f64,
    pub elevation_deg: f64,
    pub distance_km: f64,
    pub right_ascension_hours: f64,
    pub declination_deg: f64,
    pub is_visible: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmeStatus {
    pub moon: CelestialPosition,
    pub sun: CelestialPosition,
    pub doppler_144_hz: f64,
    pub doppler_432_hz: f64,
    pub doppler_1296_hz: f64,
    pub path_loss_144_db: f64,
}

pub struct AstronomyEngine;

impl AstronomyEngine {
    /// Oblicza aktualną pozycję Księżyca i Słońca oraz przesunięcie Dopplera EME dla danej pozycji na Ziemi
    pub fn calculate_eme(lat_deg: f64, lon_deg: f64, now_utc: jiff::Timestamp) -> EmeStatus {
        let julian_day = Self::datetime_to_jd(now_utc);
        let d = julian_day - 2_451_543.5; // Dni od J2000.0

        let sun_pos = Self::calculate_sun(lat_deg, lon_deg, d, julian_day);
        let moon_pos = Self::calculate_moon(lat_deg, lon_deg, d, julian_day);

        // Wyliczenie prędkości radialnej Księżyca i przesunięcia Dopplera EME
        let dt_sec = 60.0;
        let jd_next = julian_day + (dt_sec / 86400.0);
        let d_next = jd_next - 2_451_543.5;
        let moon_next = Self::calculate_moon(lat_deg, lon_deg, d_next, jd_next);

        let delta_dist_m = (moon_next.distance_km - moon_pos.distance_km) * 1000.0;
        let radial_velocity_m_s = delta_dist_m / dt_sec;

        let c = 299_792_458.0; // Prędkość światła m/s
        // Doppler w obie strony (stacja -> Księżyc -> stacja): 2 * v / c * freq
        let doppler_144 = -2.0 * (radial_velocity_m_s / c) * 144_100_000.0;
        let doppler_432 = -2.0 * (radial_velocity_m_s / c) * 432_100_000.0;
        let doppler_1296 = -2.0 * (radial_velocity_m_s / c) * 1_296_100_000.0;

        // Szacowane tłumienie trasy EME na 144 MHz (~252 dB)
        let path_loss_144 = 252.0 + 20.0 * (moon_pos.distance_km / 384_400.0).log10();

        EmeStatus {
            moon: moon_pos,
            sun: sun_pos,
            doppler_144_hz: doppler_144,
            doppler_432_hz: doppler_432,
            doppler_1296_hz: doppler_1296,
            path_loss_144_db: path_loss_144,
        }
    }

    /// Julian Day of a UTC instant: the Unix epoch is JD 2440587.5 and a day has 86 400 s.
    fn datetime_to_jd(ts: jiff::Timestamp) -> f64 {
        ts.as_second() as f64 / 86_400.0 + 2_440_587.5
    }

    fn calculate_sun(lat_deg: f64, lon_deg: f64, d: f64, jd: f64) -> CelestialPosition {
        let w = 282.9404 + 4.70935e-5 * d; // longitude of perihelion
        let a = 1.000_000; // semi-major axis
        let e = 0.016_709 - 1.151e-9 * d; // eccentricity
        let m = Self::rev(356.0470 + 0.985_600_258_5 * d); // mean anomaly

        let e_rad = m.to_radians() + e * m.to_radians().sin() * (1.0 + e * m.to_radians().cos());
        let x = a * (e_rad.cos() - e);
        let y = a * (1.0 - e * e).sqrt() * e_rad.sin();

        let r = (x * x + y * y).sqrt();
        let v = y.atan2(x).to_degrees();
        let lon = Self::rev(v + w);

        // Ekliptyka do równika
        let obl_ecl = (23.4393 - 3.563e-7 * d).to_radians();
        let x_ecl = r * lon.to_radians().cos();
        let y_ecl = r * lon.to_radians().sin();

        let x_eq = x_ecl;
        let y_eq = y_ecl * obl_ecl.cos();
        let z_eq = y_ecl * obl_ecl.sin();

        let ra_rad = y_eq.atan2(x_eq);
        let dec_rad = z_eq.atan2((x_eq * x_eq + y_eq * y_eq).sqrt());

        let sidereal_time = Self::greenwich_mean_sidereal_time(jd) + lon_deg;
        let ha_rad = (sidereal_time - ra_rad.to_degrees()).to_radians();

        let lat_rad = lat_deg.to_radians();
        let sin_alt = lat_rad.sin() * dec_rad.sin() + lat_rad.cos() * dec_rad.cos() * ha_rad.cos();
        let alt_rad = sin_alt.clamp(-1.0, 1.0).asin();

        let denom = lat_rad.cos() * alt_rad.cos();
        let cos_az = if denom.abs() > 1e-9 {
            ((dec_rad.sin() - lat_rad.sin() * alt_rad.sin()) / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let sin_ha = ha_rad.sin();
        let mut az_deg = cos_az.acos().to_degrees();
        if sin_ha > 0.0 {
            az_deg = 360.0 - az_deg;
        }

        CelestialPosition {
            azimuth_deg: az_deg,
            elevation_deg: alt_rad.to_degrees(),
            distance_km: r * 149_597_870.7,
            right_ascension_hours: Self::rev(ra_rad.to_degrees()) / 15.0,
            declination_deg: dec_rad.to_degrees(),
            is_visible: alt_rad > 0.0,
        }
    }

    fn calculate_moon(lat_deg: f64, lon_deg: f64, d: f64, jd: f64) -> CelestialPosition {
        let n = Self::rev(125.1228 - 0.052_953_808_3 * d); // Long of asc. node
        let i = 5.1454_f64.to_radians(); // Inclination
        let w = Self::rev(318.0634 + 0.164_357_322_3 * d); // Arg of perigee
        let a = 60.2666; // Earth radii
        let e = 0.054_900; // Eccentricity
        let m = Self::rev(115.3654 + 13.064_992_950_9 * d); // Mean anomaly
        let ms = Self::rev(356.0470 + 0.985_600_258_5 * d); // Sun mean anomaly
        let ws = 282.9404 + 4.70935e-5 * d;
        let ls = Self::rev(ms + ws); // Sun mean longitude
        let lm = Self::rev(n + w + m); // Moon mean longitude
        let d_elong = Self::rev(lm - ls); // Mean elongation

        let e_rad = m.to_radians() + e * m.to_radians().sin() * (1.0 + e * m.to_radians().cos());
        let x = a * (e_rad.cos() - e);
        let y = a * (1.0 - e * e).sqrt() * e_rad.sin();

        let r_base = (x * x + y * y).sqrt();
        let v = y.atan2(x).to_degrees();

        // Główne perturbacje Księżyca (ewekcja i wariacja)
        let lon_pert = -1.274 * (m - 2.0 * d_elong).to_radians().sin()
            + 0.658 * (2.0 * d_elong).to_radians().sin()
            - 0.186 * ms.to_radians().sin();
        let r = r_base
            - 0.58 * (m - 2.0 * d_elong).to_radians().cos()
            - 0.46 * (2.0 * d_elong).to_radians().cos();

        let vw_rad = (v + w + lon_pert).to_radians();
        let x_ecl = r
            * (n.to_radians().cos() * vw_rad.cos() - n.to_radians().sin() * vw_rad.sin() * i.cos());
        let y_ecl = r
            * (n.to_radians().sin() * vw_rad.cos() + n.to_radians().cos() * vw_rad.sin() * i.cos());
        let z_ecl = r * vw_rad.sin() * i.sin();

        let obl_ecl = (23.4393 - 3.563e-7 * d).to_radians();
        let x_eq = x_ecl;
        let y_eq = y_ecl * obl_ecl.cos() - z_ecl * obl_ecl.sin();
        let z_eq = y_ecl * obl_ecl.sin() + z_ecl * obl_ecl.cos();

        // Pozycja obserwatora w promieniach Ziemi (poprawka topocentryczna + obrót Ziemi)
        let lat_rad = lat_deg.to_radians();
        let lst_rad = (Self::greenwich_mean_sidereal_time(jd) + lon_deg).to_radians();
        let obs_x = lat_rad.cos() * lst_rad.cos();
        let obs_y = lat_rad.cos() * lst_rad.sin();
        let obs_z = lat_rad.sin();

        let dx = x_eq - obs_x;
        let dy = y_eq - obs_y;
        let dz = z_eq - obs_z;
        let r_topo = (dx * dx + dy * dy + dz * dz).sqrt();

        let ra_rad = dy.atan2(dx);
        let dec_rad = dz.atan2((dx * dx + dy * dy).sqrt());

        let ha_rad = lst_rad - ra_rad;

        let sin_alt = lat_rad.sin() * dec_rad.sin() + lat_rad.cos() * dec_rad.cos() * ha_rad.cos();
        let alt_rad = sin_alt.clamp(-1.0, 1.0).asin();

        let denom = lat_rad.cos() * alt_rad.cos();
        let cos_az = if denom.abs() > 1e-9 {
            ((dec_rad.sin() - lat_rad.sin() * alt_rad.sin()) / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let sin_ha = ha_rad.sin();
        let mut az_deg = cos_az.acos().to_degrees();
        if sin_ha > 0.0 {
            az_deg = 360.0 - az_deg;
        }

        let dist_km = r_topo * 6378.137;

        CelestialPosition {
            azimuth_deg: az_deg,
            elevation_deg: alt_rad.to_degrees(),
            distance_km: dist_km,
            right_ascension_hours: Self::rev(ra_rad.to_degrees()) / 15.0,
            declination_deg: dec_rad.to_degrees(),
            is_visible: alt_rad > 0.0,
        }
    }

    fn greenwich_mean_sidereal_time(jd: f64) -> f64 {
        let d = jd - 2_451_545.0;
        let gmst = 280.460_618_37 + 360.985_647_366_29 * d;
        Self::rev(gmst)
    }

    fn rev(angle: f64) -> f64 {
        let mut a = angle % 360.0;
        if a < 0.0 {
            a += 360.0;
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Obserwator: Wrocław (JO81WA).
    const WROCLAW: (f64, f64) = (51.1079, 17.0385);
    /// Promień równikowy Ziemi użyty przez model (km).
    const EARTH_RADIUS_KM: f64 = 6378.137;
    /// Fizyczne skrajności geocentrycznej odległości Księżyca (km): najbliższe perygeum
    /// ~356 400 km, najdalsze apogeum ~406 700 km.
    const PERIGEE_MIN_KM: f64 = 356_400.0;
    const APOGEE_MAX_KM: f64 = 406_700.0;
    /// Dokładność uproszczonego modelu (główne perturbacje) dla odległości (km).
    const MODEL_TOLERANCE_KM: f64 = 500.0;

    fn eme_at(utc: &str) -> EmeStatus {
        let ts = utc.parse::<jiff::Timestamp>().unwrap();
        AstronomyEngine::calculate_eme(WROCLAW.0, WROCLAW.1, ts)
    }

    /// `calculate_eme` zwraca odległość **topocentryczną** (od obserwatora, nie od środka Ziemi):
    /// różni się od geocentrycznej najwyżej o promień Ziemi, więc fizyczny zakres to
    /// ~350 000 km (perygeum, Księżyc w zenicie) do ~413 100 km (apogeum, Księżyc w nadirze).
    fn assert_physical(utc: &str, eme: &EmeStatus) {
        let min = PERIGEE_MIN_KM - EARTH_RADIUS_KM - MODEL_TOLERANCE_KM;
        let max = APOGEE_MAX_KM + EARTH_RADIUS_KM + MODEL_TOLERANCE_KM;
        let km = eme.moon.distance_km;
        assert!(
            (min..=max).contains(&km),
            "{utc}: topocentric Moon distance {km:.0} km outside [{min:.0}, {max:.0}]"
        );
        assert!(eme.sun.distance_km >= 140_000_000.0, "{utc}: Sun distance");
        assert!(
            (250.0..=255.0).contains(&eme.path_loss_144_db),
            "{utc}: EME path loss {} dB",
            eme.path_loss_144_db
        );
    }

    /// Stałe chwile UTC zamiast zegara: wynik nie zależy od dnia uruchomienia testu.
    #[test]
    fn test_lunar_coordinates() {
        // Perygeum 2016-11-14 11:23 UTC (geocentrycznie 356 509 km), Księżyc pod horyzontem
        // Wrocławia — odległość topocentryczna większa od geocentrycznej, ale < 1 R⊕ różnicy.
        let utc = "2016-11-14T11:23:00Z";
        let perigee = eme_at(utc);
        assert_physical(utc, &perigee);
        let km = perigee.moon.distance_km;
        assert!(
            (356_509.0 - EARTH_RADIUS_KM - MODEL_TOLERANCE_KM
                ..=356_509.0 + EARTH_RADIUS_KM + MODEL_TOLERANCE_KM)
                .contains(&km),
            "{utc}: perigee distance {km:.0} km"
        );
        assert!(
            !perigee.moon.is_visible,
            "{utc}: the Moon is below the horizon"
        );

        // Apogeum 2019-09-13 13:32 UTC (geocentrycznie 406 377 km).
        let utc = "2019-09-13T13:32:00Z";
        let apogee = eme_at(utc);
        assert_physical(utc, &apogee);
        let km = apogee.moon.distance_km;
        assert!(
            (406_377.0 - EARTH_RADIUS_KM - MODEL_TOLERANCE_KM
                ..=406_377.0 + EARTH_RADIUS_KM + MODEL_TOLERANCE_KM)
                .contains(&km),
            "{utc}: apogee distance {km:.0} km"
        );
        assert!(km > perigee.moon.distance_km + 40_000.0);

        // Regresja 2026-12-10: blisko apogeum, Księżyc ~51° pod horyzontem — topocentrycznie
        // ponad 410 000 km (dawna, zbyt ciasna granica testu zależnego od zegara).
        let utc = "2026-12-10T21:26:00Z";
        let regression = eme_at(utc);
        assert_physical(utc, &regression);
        assert!(regression.moon.distance_km > 410_000.0);
        assert!(!regression.moon.is_visible);
    }

    /// Przegląd całego roku co 6 h: każda odległość mieści się w zakresie fizycznym.
    #[test]
    fn lunar_distance_stays_physical_over_a_year() {
        let start = "2026-01-01T00:00:00Z".parse::<jiff::Timestamp>().unwrap();
        let (mut min, mut max) = (f64::MAX, f64::MIN);
        for step in 0..(365 * 4) {
            let ts = start
                .checked_add(jiff::SignedDuration::from_hours(6 * step))
                .unwrap();
            let eme = AstronomyEngine::calculate_eme(WROCLAW.0, WROCLAW.1, ts);
            assert_physical(&ts.to_string(), &eme);
            min = min.min(eme.moon.distance_km);
            max = max.max(eme.moon.distance_km);
        }
        // Rok obejmuje kilkanaście perygeów i apogeów: zakres musi je pokazać.
        assert!(
            min < 362_000.0 && max > 404_000.0,
            "range {min:.0}..{max:.0} km"
        );
    }

    #[test]
    fn julian_day_matches_the_calendar_algorithm() {
        let jd = |s: &str| AstronomyEngine::datetime_to_jd(s.parse::<jiff::Timestamp>().unwrap());
        assert_eq!(jd("1970-01-01T00:00:00Z"), 2_440_587.5);
        assert_eq!(jd("2000-01-01T12:00:00Z"), 2_451_545.0);
        assert_eq!(jd("2026-03-01T18:00:00Z"), 2_461_101.25);
    }
}
