// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zaliczenie jednego QSO w zawodach: czy się liczy, ile daje punktów i które mnożniki.
//!
//! To jedyne źródło reguł mnożników. Z [`qso_credit`] i [`iaru_credit`] korzysta punktacja
//! (`score_*`, [`super::score_iaru_hf`]) i ocena spotów w zawodach (`core::contest_spot`), więc
//! spot nie może pokazać mnożnika, którego punktacja by nie zaliczyła.

use super::*;

/// Rodzaj mnożnika.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MultType {
    /// Kraj DXCC albo jednostka z listy WAE.
    Country,
    /// Prefiks WPX.
    Prefix,
    CqZone,
    ItuZone,
    /// Stacja HQ albo urzędnik IARU.
    IaruHq,
    /// Stan USA albo prowincja Kanady.
    UsStateOrProvince,
    /// Województwo (SP DX).
    Voivodeship,
    /// Pierwsza litera DOK (WAG).
    Dok,
    /// Rok pierwszej licencji (EU HF).
    LicenceYear,
    /// Prowincja Hiszpanii.
    SpanishProvince,
    /// Kanton Szwajcarii.
    Canton,
    /// Obwód Ukrainy.
    Oblast,
}

impl MultType {
    /// Ile różnych wartości może mieć mnożnik na jednym paśmie; `None` — lista jest otwarta.
    #[must_use]
    pub fn total(self) -> Option<usize> {
        use crate::core::contest_multipliers as tables;
        match self {
            Self::Country | Self::Prefix | Self::IaruHq => None,
            Self::CqZone => Some(40),
            Self::ItuZone => Some(90),
            Self::UsStateOrProvince => {
                Some(tables::US_CONTIGUOUS_STATES_AND_DC.len() + tables::VE_PROVINCES.len())
            }
            Self::Voivodeship => Some(SP_VOIVODESHIPS.len()),
            Self::Dok => Some(tables::WAG_DOK_DISTRICTS.len()),
            Self::LicenceYear => Some(100),
            Self::SpanishProvince => Some(tables::SPANISH_PROVINCES.len()),
            Self::Canton => Some(tables::SWISS_CANTONS.len()),
            Self::Oblast => Some(tables::UKRAINIAN_OBLASTS.len()),
        }
    }
}

/// Mnożnik: dwa QSO z tym samym kluczem dają jeden mnożnik.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MultKey {
    /// Pasmo; puste, gdy mnożnik liczy się raz w całych zawodach, a w WAG pasmo z emisją
    /// ([`mult_place`]).
    pub band: String,
    pub kind: MultType,
    pub value: String,
}

/// Co daje QSO, które się liczy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QsoCredit {
    pub points: u32,
    pub mults: Vec<MultKey>,
    /// Mnożniki, które ta stacja daje, ale których w rekordzie nie ma, bo podaje je dopiero
    /// wymiana.
    pub awaited: Vec<MultType>,
}

impl QsoCredit {
    fn new(points: u32) -> Self {
        Self {
            points,
            ..Self::default()
        }
    }

    /// Dopisuje mnożnik, a gdy wartości nie ma — zapamiętuje, że podaje ją wymiana.
    fn add(&mut self, band: &str, kind: MultType, value: Option<impl Into<String>>) {
        match value {
            Some(value) => self.mults.push(MultKey {
                band: crate::core::bandplan::band_key(band).to_string(),
                kind,
                value: value.into(),
            }),
            None => self.awaited.push(kind),
        }
    }
}

/// Czy pasmo i emisja QSO są dozwolone w zawodach.
pub(crate) fn is_accepted(profile: &ContestProfile, q: &QsoRecord) -> bool {
    validate_band(profile, &q.band, q.freq).is_ok() && validate_mode(profile, &q.mode).is_ok()
}

/// Punktacja zawodów `id`: suma [`qso_credit`] pierwszych QSO o danym kluczu duplikatu, w
/// kolejności `qsos`. QSO, które się nie liczy, też zajmuje swój klucz.
pub(super) fn score(
    id: ContestId,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(id);
    let mut points = 0;
    let mut mults = HashSet::new();
    let mut seen = HashSet::new();
    for q in qsos {
        if !is_accepted(&profile, q) || !seen.insert(contest_dedup_key(&profile, q)) {
            continue;
        }
        if let Some(credit) = qso_credit(id, my_dxcc, my_cqzone, q) {
            points += credit.points;
            mults.extend(credit.mults);
        }
    }
    let mult_count = mults.len() as u32;
    (points, mult_count, points * mult_count)
}

/// Gdzie liczy się mnożnik QSO: pasmo, a w WAG pasmo osobno w CW i w fonii (regulamin DARC od
/// 2024 r.).
#[must_use]
pub(crate) fn mult_place(id: ContestId, q: &QsoRecord) -> String {
    let band = q.band.trim().to_ascii_lowercase();
    if id != ContestId::Wag {
        return band;
    }
    let mode = if crate::core::cabrillo::cabrillo_mode(&q.mode) == "CW" {
        "cw"
    } else {
        "ph"
    };
    format!("{band} {mode}")
}

/// Strefa CQ w CQ WW: z odebranej wymiany, a bez niej z rekordu.
fn cq_zone(q: &QsoRecord) -> Option<String> {
    let words = q.srx_string.iter().flat_map(|text| text.split_whitespace());
    let received = words.filter_map(|word| word.parse::<u32>().ok());
    let zone = received
        .chain(q.cqz)
        .chain(q.srx)
        .find(|zone| (1..=40).contains(zone))?;
    Some(format!("{zone:02}"))
}

fn state_or_province(q: &QsoRecord) -> Option<&'static str> {
    extract_exchange_token(q, is_w_ve_station(q), normalize_us_ve_mult)
}

fn wpx_prefix(q: &QsoRecord) -> Option<String> {
    Some(crate::core::prefix::extract_wpx_prefix(&q.callsign)).filter(|p| !p.is_empty())
}

/// Zaliczenie QSO w zawodach `id` dla stacji z kraju `my_dxcc` i strefy `my_cqzone`; `None` —
/// QSO nie daje punktów ani mnożnika. Pasmo, emisję i powtórzenia sprawdza wywołujący.
#[must_use]
pub fn qso_credit(id: ContestId, my_dxcc: u32, my_cqzone: u8, q: &QsoRecord) -> Option<QsoCredit> {
    let band = q.band.trim().to_ascii_lowercase();
    let own_country = q.dxcc == Some(my_dxcc);
    let my_cont = || {
        // Cała Turcja jest w strefie 20, więc o części europejskiej (TA1) mówi tylko własny znak.
        let own = q.station_callsign.as_deref().unwrap_or_default();
        if my_dxcc == 390 && crate::core::contest_multipliers::detect_wae_entity(own) == Some("TA1")
        {
            return "EU";
        }
        station_continent(my_dxcc, my_cqzone)
    };
    Some(match id {
        ContestId::SpDx => {
            let their_is_sp = is_polish_station(q);
            if my_dxcc == 269 {
                if their_is_sp {
                    return None;
                }
                let points = if qso_continent(q) == "EU" { 1 } else { 3 };
                let mut credit = QsoCredit::new(points);
                let country = q.dxcc.filter(|&d| d > 0 && d != 269);
                credit.add(&q.band, MultType::Country, country.map(|d| format!("D{d}")));
                credit
            } else {
                if !their_is_sp {
                    return None;
                }
                let mut credit = QsoCredit::new(3);
                credit.add(&q.band, MultType::Voivodeship, extract_sp_voivodeship(q));
                credit
            }
        }
        ContestId::CqWwCw | ContestId::CqWwSsb => {
            let my_cont = my_cont();
            let points = if own_country {
                0
            } else if qso_continent(q) != my_cont {
                3
            } else if my_cont == "NA" {
                2
            } else {
                1
            };
            let mut credit = QsoCredit::new(points);
            credit.add(&band, MultType::CqZone, cq_zone(q));
            // Regulamin IV.C.2: stacja `/MM` daje tylko strefę.
            if !is_maritime_mobile(&q.callsign) {
                credit.add(&band, MultType::Country, country_mult_key(q, true));
            }
            credit
        }
        ContestId::CqWwRtty => {
            let points = if own_country {
                1
            } else if qso_continent(q) == my_cont() {
                2
            } else {
                3
            };
            let mut credit = QsoCredit::new(points);
            credit.add(&band, MultType::CqZone, cq_zone(q));
            // Regulamin IV.C.2: stacja `/MM` daje tylko strefę.
            if is_maritime_mobile(&q.callsign) {
                return Some(credit);
            }
            credit.add(&band, MultType::Country, country_mult_key(q, true));
            if is_w_ve_station(q) {
                credit.add(&band, MultType::UsStateOrProvince, state_or_province(q));
            }
            credit
        }
        ContestId::ArrlDxCw | ContestId::ArrlDxSsb => {
            let my_is_wve = is_w_ve_dxcc(my_dxcc);
            if my_is_wve == is_w_ve_station(q) {
                return None;
            }
            let mut credit = QsoCredit::new(3);
            if my_is_wve {
                // Regulamin OPRG.5.1: stacja `/MM` albo `/AM` daje tylko punkty.
                if !is_outside_countries(&q.callsign) {
                    credit.add(&band, MultType::Country, country_mult_key(q, false));
                }
            } else {
                credit.add(&band, MultType::UsStateOrProvince, state_or_province(q));
            }
            credit
        }
        ContestId::Cq160Cw | ContestId::Cq160Ssb => {
            // Mnożniki raz w całych zawodach.
            if is_maritime_mobile(&q.callsign) {
                return Some(QsoCredit::new(5));
            }
            let points = if own_country {
                2
            } else if qso_continent(q) == my_cont() {
                5
            } else {
                10
            };
            let mut credit = QsoCredit::new(points);
            if is_w_ve_station(q) {
                credit.add("", MultType::UsStateOrProvince, state_or_province(q));
            } else {
                credit.add("", MultType::Country, country_mult_key(q, true));
            }
            credit
        }
        ContestId::CqWpxRtty => {
            let points = if own_country {
                1
            } else if qso_continent(q) == my_cont() {
                2
            } else {
                3
            };
            let low = band == "80m" || band == "40m";
            let mut credit = QsoCredit::new(if low { points * 2 } else { points });
            credit.add("", MultType::Prefix, wpx_prefix(q));
            credit
        }
        ContestId::CqWpxCw | ContestId::CqWpxSsb => {
            if !is_valid_wpx_band(&q.band) {
                return None;
            }
            let my_cont = my_cont();
            let points = if own_country {
                1
            } else {
                let base = if qso_continent(q) != my_cont {
                    3
                } else if my_cont == "NA" {
                    2
                } else {
                    1
                };
                if is_low_band(&q.band) { base * 2 } else { base }
            };
            let mut credit = QsoCredit::new(points);
            credit.add("", MultType::Prefix, wpx_prefix(q));
            credit
        }
        ContestId::Wag => {
            let their_is_dl = is_dl_station(q);
            let place = mult_place(id, q);
            if my_dxcc == 230 {
                let points = if their_is_dl {
                    1
                } else if qso_continent(q) == "EU" {
                    3
                } else {
                    5
                };
                let mut credit = QsoCredit::new(points);
                // Kraje DXCC i WAE oraz IG9/IH9.
                credit.add(&place, MultType::Country, country_mult_key(q, true));
                credit
            } else {
                if !their_is_dl {
                    return None;
                }
                let mut credit = QsoCredit::new(3);
                let dok = extract_exchange_token(q, false, extract_wag_dok_district);
                credit.add(&place, MultType::Dok, dok);
                credit
            }
        }
        ContestId::EuHf => {
            if my_cont() != "EU" || qso_continent(q) != "EU" {
                return None;
            }
            let mut credit = QsoCredit::new(1);
            credit.add(&band, MultType::LicenceYear, extract_two_digit_year(q));
            credit
        }
        ContestId::KingOfSpainCw | ContestId::KingOfSpainSsb => {
            let their_is_ea = is_ea_station(q);
            let mut credit = QsoCredit::new(match (is_ea_dxcc(my_dxcc), their_is_ea) {
                (true, true) => 2,
                (false, true) => 3,
                (_, false) => 1,
            });
            credit.add(&band, MultType::Country, country_mult_key(q, false));
            let province = extract_exchange_token(q, their_is_ea, normalize_ea_province);
            if their_is_ea || province.is_some() {
                credit.add(&band, MultType::SpanishProvince, province);
            }
            credit
        }
        ContestId::Helvetia => {
            let canton = extract_exchange_token(q, has_canton(q), normalize_hb_canton);
            let points = if is_hb_station(q) || canton.is_some() {
                10
            } else if qso_continent(q) == my_cont() {
                1
            } else {
                3
            };
            let mut credit = QsoCredit::new(points);
            credit.add(&band, MultType::Country, country_mult_key(q, false));
            // Liechtenstein (HB0) nie ma kantonu.
            if canton.is_some() || has_canton(q) {
                credit.add(&band, MultType::Canton, canton);
            }
            credit
        }
        ContestId::MarconiMemorial => {
            let mut credit = QsoCredit::new(1);
            credit.add(&band, MultType::Country, country_mult_key(q, false));
            credit
        }
        ContestId::AllAsianCw | ContestId::AllAsianSsb => {
            let weight = match band.as_str() {
                "160m" => 3,
                "80m" | "10m" => 2,
                _ => 1,
            };
            let their_is_as = qso_continent(q) == "AS";
            // Regulamin 7(4): stacja `/MM` nie daje mnożnika, a stacji z Azji daje punkty jak
            // druga stacja z Azji.
            let maritime = is_maritime_mobile(&q.callsign);
            if my_cont() == "AS" {
                if maritime {
                    return Some(QsoCredit::new(weight));
                }
                if own_country {
                    return None;
                }
                let mut credit = QsoCredit::new(if their_is_as { weight } else { weight * 3 });
                credit.add(&band, MultType::Country, country_mult_key(q, false));
                credit
            } else {
                if !their_is_as {
                    return None;
                }
                let mut credit = QsoCredit::new(weight);
                if !maritime {
                    credit.add(&band, MultType::Prefix, wpx_prefix(q));
                }
                credit
            }
        }
        ContestId::UkrainianDx => {
            let from_abroad = my_dxcc != 288 && is_ur_station(q);
            let points = if from_abroad {
                10
            } else if own_country {
                1
            } else if qso_continent(q) == my_cont() {
                2
            } else {
                3
            };
            let mut credit = QsoCredit::new(points);
            credit.add(&band, MultType::Country, country_mult_key(q, true));
            if from_abroad {
                let oblast = extract_exchange_token(q, from_abroad, normalize_ur_oblast);
                credit.add(&band, MultType::Oblast, oblast);
            }
            credit
        }
    })
}

/// Zaliczenie QSO w IARU HF dla stacji ze strefy ITU `my_ituz` i kontynentu `my_continent`.
/// `None` — bez strefy i skrótu HQ QSO się nie liczy. `continent` podaje kontynent
/// korespondenta.
#[must_use]
pub fn iaru_credit(
    my_ituz: u32,
    my_continent: &str,
    q: &QsoRecord,
    continent: impl FnOnce() -> Option<String>,
) -> Option<QsoCredit> {
    let mult = iaru_mult(q)?;
    let points = match &mult {
        IaruMult::Hq(_) => 1,
        IaruMult::Zone(z) if *z == my_ituz => 1,
        IaruMult::Zone(_) => match continent() {
            Some(cont) if !my_continent.is_empty() && !cont.eq_ignore_ascii_case(my_continent) => 5,
            _ => 3,
        },
    };
    let mut credit = QsoCredit::new(points);
    let band = q.band.trim().to_ascii_lowercase();
    let (kind, value) = match mult {
        IaruMult::Zone(zone) => (MultType::ItuZone, format!("{zone:02}")),
        IaruMult::Hq(hq) => (MultType::IaruHq, hq),
    };
    credit.add(&band, kind, Some(value));
    Some(credit)
}

/// Klucz duplikatu IARU HF (znak, pasmo, CW albo fonia); `None` — pasmo albo emisja spoza zawodów.
#[must_use]
pub fn iaru_dedup_key(q: &QsoRecord) -> Option<String> {
    let band = q.band.trim().to_ascii_lowercase();
    if !IARU_HF_BANDS.contains(&band.as_str()) {
        return None;
    }
    let mode = iaru_mode_group(&q.mode)?;
    let call = q.callsign.trim().to_ascii_uppercase();
    Some(format!("{call}:{band}:{mode}"))
}
