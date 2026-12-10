// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::qso::QsoRecord;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Lista 50 stanów USA w programie WAS (Worked All States)
pub const US_STATES: [&str; 50] = [
    "AK", "AL", "AR", "AZ", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "IA", "ID", "IL", "IN", "KS",
    "KY", "LA", "MA", "MD", "ME", "MI", "MN", "MO", "MS", "MT", "NC", "ND", "NE", "NH", "NJ", "NM",
    "NV", "NY", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VA", "VT", "WA", "WI",
    "WV", "WY",
];

/// 6 kontynentów w programie WAC (Worked All Continents — Antarktyda `AN` nie należy do WAC).
pub const CONTINENTS: [&str; 6] = ["AF", "AS", "EU", "NA", "OC", "SA"];

/// 5 dodatkowych europejskich encji WAE poza listą DXCC (DARC WAE Award).
pub const WAE_EUROPEAN_EXTRA_ENTITIES: [&str; 5] = ["4U1V", "GM/S", "IT9", "JW/B", "TA1"];

/// Czy łączność kwalifikuje się do dyplomu ARRL VUCC (pasma ≥ 50 MHz / 6m i wyżej lub satelity SAT).
pub fn is_vucc_eligible(band: &str, prop_mode: Option<&str>) -> bool {
    if prop_mode.is_some_and(|p| p.trim().eq_ignore_ascii_case("SAT")) {
        return true;
    }
    matches!(
        band.trim().to_ascii_lowercase().as_str(),
        "6m" | "4m"
            | "2m"
            | "1.25m"
            | "70cm"
            | "33cm"
            | "23cm"
            | "13cm"
            | "9cm"
            | "6cm"
            | "3cm"
            | "1.25cm"
            | "6mm"
            | "4mm"
            | "2.5mm"
            | "2mm"
            | "1mm"
            | "submm"
    )
}

/// Klucz pasma dla dyplomu VUCC (per pasmo lub `SAT`).
fn vucc_band_key(band: &str, prop_mode: Option<&str>) -> String {
    if prop_mode.is_some_and(|p| p.trim().eq_ignore_ascii_case("SAT")) {
        "SAT".to_string()
    } else {
        band.trim().to_ascii_lowercase()
    }
}

/// Normalizuje stan USA dla dyplomu ARRL WAS: wymaga DXCC USA (`291`, `6`, `110`)
/// oraz mapuje `DC` (District of Columbia) na `MD` (Maryland) zgodnie z regulaminem WAS.
pub fn normalize_was_state(state: &str, dxcc: Option<u32>) -> Option<String> {
    if !matches!(dxcc, Some(291 | 6 | 110)) {
        return None;
    }
    let clean = state.trim().to_ascii_uppercase();
    let mapped = if clean == "DC" { "MD" } else { clean.as_str() };
    US_STATES.contains(&mapped).then(|| mapped.to_string())
}

/// Status łączności względem dyplomów (do podświetleń i alarmów w locie)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QsoAwardStatus {
    pub is_worked_b4: bool, // Czy ta sama stacja była już pracowana na tym samym paśmie i emisji
    pub is_new_dxcc: bool,  // Nowy kraj DXCC (All Time New One - ATNO)
    pub is_new_band: bool,  // Nowe pasmo dla danego kraju DXCC
    pub is_new_mode: bool,  // Nowa emisja dla danego kraju DXCC
    pub is_new_pga: bool,   // Nowa gmina polska w programie PGA
    pub is_new_waz: bool,   // Nowa strefa CQ (WAZ 1-40)
    pub is_new_was: bool,   // Nowy stan USA (WAS)
    pub is_new_wac: bool,   // Nowy kontynent (WAC)
    pub is_new_iota: bool,  // Nowa wyspa IOTA
}

/// Okręgi Polskiego Związku Krótkofalowców (PZK) i województwa
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolishDistrictInfo {
    pub district: u8,
    pub voivodeships: Vec<String>,
}

pub const WAE_EUROPEAN_ENTITIES: &[u32] = &[
    14, 21, 27, 40, 45, 54, 61, 106, 114, 118, 122, 125, 126, 145, 149, 163, 179, 203, 206, 209,
    212, 214, 221, 222, 223, 224, 225, 227, 230, 233, 236, 239, 245, 246, 248, 251, 254, 256, 257,
    259, 260, 263, 265, 266, 269, 272, 275, 278, 279, 281, 283, 284, 287, 288, 294, 296, 496, 497,
    499, 501, 502, 503, 504, 514, 515, 520,
];

pub const SP_DISTRICTS: &[&str] = &[
    "SP1", "SP2", "SP3", "SP4", "SP5", "SP6", "SP7", "SP8", "SP9", "SO1", "SO2", "SO3", "SO4",
    "SO5", "SO6", "SO7", "SO8", "SO9", "SN1", "SN2", "SN3", "SN4", "SN5", "SN6", "SN7", "SN8",
    "SN9", "3Z1", "3Z2", "3Z3", "3Z4", "3Z5", "3Z6", "3Z7", "3Z8", "3Z9", "HF1", "HF2", "HF3",
    "HF4", "HF5", "HF6", "HF7", "HF8", "HF9", "SQ1", "SQ2", "SQ3", "SQ4", "SQ5", "SQ6", "SQ7",
    "SQ8", "SQ9", "SR1", "SR2", "SR3", "SR4", "SR5", "SR6", "SR7", "SR8", "SR9",
];

fn parse_sp_call(callsign: &str) -> Option<(&'static str, u8)> {
    let call = callsign.trim().to_uppercase();
    let parts: Vec<&str> = call.split('/').collect();
    let base = parts.first().copied().unwrap_or(&call);

    let portable_digit = parts
        .get(1..)
        .and_then(|rest_parts| {
            rest_parts
                .iter()
                .rev()
                .find(|p| p.len() == 1 && p.chars().all(|c| c.is_ascii_digit() && c != '0'))
        })
        .and_then(|s| s.chars().next());

    for prefix in &["SP", "SQ", "SO", "SN", "3Z", "HF", "SR"] {
        if let Some(rest) = base.strip_prefix(prefix) {
            if let Some(d) = portable_digit {
                return Some((prefix, d.to_digit(10)? as u8));
            }
            if let Some(digit) = rest.chars().find(char::is_ascii_digit)
                && digit != '0'
            {
                return Some((prefix, digit.to_digit(10)? as u8));
            }
        }
    }
    None
}

pub fn extract_sp_district(callsign: &str) -> Option<String> {
    parse_sp_call(callsign).map(|(prefix, digit)| format!("{prefix}{digit}"))
}

/// Waliduje format referencji programu WWFF (np. SPFF-0001, OKFF-0123).
pub fn is_valid_wwff_ref(reference: &str) -> bool {
    let trimmed = reference.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 2 {
        return false;
    }
    let prefix = parts[0];
    let num = parts[1];
    if !prefix.ends_with("FF") && !prefix.ends_with("ff") {
        return false;
    }
    let call_pfx = &prefix[..prefix.len() - 2];
    if call_pfx.is_empty()
        || call_pfx.len() > 4
        || !call_pfx.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return false;
    }
    num.len() == 4 && num.chars().all(|c| c.is_ascii_digit())
}

/// Waliduje format referencji programu RDA (np. MA-01, MO-12).
pub fn is_valid_rda_ref(reference: &str) -> bool {
    let trimmed = reference.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 2 {
        return false;
    }
    let oblast = parts[0];
    let num = parts[1];
    oblast.len() == 2
        && oblast.chars().all(|c| c.is_ascii_alphabetic())
        && num.len() == 2
        && num.chars().all(|c| c.is_ascii_digit())
}

/// Normalizuje referencję WWFF (uppercase, trim). Zwraca Some(ref) jeśli poprawna.
pub fn normalize_wwff_ref(reference: &str) -> Option<String> {
    let clean = reference.trim().to_uppercase();
    if is_valid_wwff_ref(&clean) {
        Some(clean)
    } else {
        None
    }
}

/// Normalizuje referencję RDA (uppercase, trim). Zwraca Some(ref) jeśli poprawna.
pub fn normalize_rda_ref(reference: &str) -> Option<String> {
    let clean = reference.trim().to_uppercase();
    if is_valid_rda_ref(&clean) {
        Some(clean)
    } else {
        None
    }
}

/// Ekstrahuje referencję WWFF z dowolnego ciągu znaków.
pub fn extract_wwff_reference(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ':') {
        let trimmed = token.trim();
        if let Some(norm) = normalize_wwff_ref(trimmed) {
            return Some(norm);
        }
    }
    None
}

/// Ekstrahuje referencję RDA z dowolnego ciągu znaków.
pub fn extract_rda_reference(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ':') {
        let trimmed = token.trim();
        if let Some(norm) = normalize_rda_ref(trimmed) {
            return Some(norm);
        }
    }
    None
}

/// Silnik śledzenia postępu dyplomowego (krajowego i międzynarodowego)
pub struct AwardsEngine {
    pub scoped_journal_id: Option<String>,
    pub worked_calls: HashSet<(String, String, String)>,
    pub worked_dxcc_all: HashSet<u32>,
    pub worked_dxcc_band: HashSet<(u32, String)>,
    pub worked_dxcc_mode: HashSet<(u32, String)>,
    pub confirmed_dxcc: HashSet<u32>,
    pub worked_waz: HashSet<u32>,
    pub confirmed_waz: HashSet<u32>,
    pub worked_was: HashSet<String>,
    pub confirmed_was: HashSet<String>,
    pub worked_wac: HashSet<String>,
    pub confirmed_wac: HashSet<String>,
    pub worked_wpx: HashSet<String>,
    pub worked_vucc: HashSet<String>,
    pub worked_vucc_band: HashSet<(String, String)>,
    pub worked_iota: HashSet<String>,
    pub worked_sota: HashSet<String>,
    pub worked_pota: HashSet<String>,
    pub worked_pga: HashSet<String>,

    pub worked_sp_districts: HashSet<String>,
    pub confirmed_sp_districts: HashSet<String>,
    pub worked_wae: HashSet<u32>,
    pub confirmed_wae: HashSet<u32>,
    pub worked_wae_extra: HashSet<String>,
    pub confirmed_wae_extra: HashSet<String>,
    pub worked_wwff: HashSet<String>,
    pub confirmed_wwff: HashSet<String>,
    pub worked_rda: HashSet<String>,
    pub confirmed_rda: HashSet<String>,

    // Szczegółowe mapy łączności dla programów (podgląd w zakładce Inne)
    pub details_wpx: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    pub details_iota: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    pub details_vucc: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    pub details_sota: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    pub details_pota: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    pub details_pga: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    /// Łączności per referencja WWFF (zakładka WWFF, STAGE-V141 #6).
    pub details_wwff: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
    /// Łączności per referencja RDA (zakładka RDA, STAGE-V141 #6).
    pub details_rda: std::collections::HashMap<String, Vec<AwardWorkedRecord>>,
}

/// Szczegółowy rekord zaliczonej łączności dla dyplomów z zakładki "Inne"
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AwardWorkedRecord {
    pub key: String, // np. "SP6", "EU-001", "JO81", "WR01", "SP/SZ-001", "SP-0001"
    pub callsign: String,
    pub band: String,
    pub mode: String,
    pub qso_date: String,
    pub is_confirmed: bool,
}

impl AwardWorkedRecord {
    /// Rekord łączności `qso` zaliczającej referencję `key`.
    fn of(qso: &QsoRecord, key: String, is_confirmed: bool) -> Self {
        Self {
            key,
            callsign: qso.callsign.clone(),
            band: qso.band.clone(),
            mode: qso.mode.clone(),
            qso_date: qso.qso_date.clone(),
            is_confirmed,
        }
    }
}

impl Default for AwardsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AwardsEngine {
    pub fn new() -> Self {
        Self {
            scoped_journal_id: None,
            worked_calls: HashSet::new(),
            worked_dxcc_all: HashSet::new(),
            worked_dxcc_band: HashSet::new(),
            worked_dxcc_mode: HashSet::new(),
            confirmed_dxcc: HashSet::new(),
            worked_waz: HashSet::new(),
            confirmed_waz: HashSet::new(),
            worked_was: HashSet::new(),
            confirmed_was: HashSet::new(),
            worked_wac: HashSet::new(),
            confirmed_wac: HashSet::new(),
            worked_wpx: HashSet::new(),
            worked_vucc: HashSet::new(),
            worked_vucc_band: HashSet::new(),
            worked_iota: HashSet::new(),
            worked_sota: HashSet::new(),
            worked_pota: HashSet::new(),
            worked_pga: HashSet::new(),
            worked_sp_districts: HashSet::new(),
            confirmed_sp_districts: HashSet::new(),
            worked_wae: HashSet::new(),
            confirmed_wae: HashSet::new(),
            worked_wae_extra: HashSet::new(),
            confirmed_wae_extra: HashSet::new(),
            worked_wwff: HashSet::new(),
            confirmed_wwff: HashSet::new(),
            worked_rda: HashSet::new(),
            confirmed_rda: HashSet::new(),
            details_wpx: std::collections::HashMap::new(),
            details_iota: std::collections::HashMap::new(),
            details_vucc: std::collections::HashMap::new(),
            details_sota: std::collections::HashMap::new(),
            details_pota: std::collections::HashMap::new(),
            details_pga: std::collections::HashMap::new(),
            details_wwff: std::collections::HashMap::new(),
            details_rda: std::collections::HashMap::new(),
        }
    }

    /// Pusty stan dyplomów ograniczony do dziennika `journal_id` (przebudowa strumieniowa
    /// rekordami [`Self::register_qso_record`], `v1.5.0` #5).
    #[must_use]
    pub fn for_journal(journal_id: &str) -> Self {
        let mut engine = Self::new();
        engine.scoped_journal_id = Some(journal_id.to_string());
        engine
    }

    /// Odbudowuje stan dyplomów wyłącznie dla wskazanego dziennika (DATA-005)
    pub fn rebuild_for_journal(&mut self, journal_id: &str, qsos: &[QsoRecord]) {
        *self = Self::for_journal(journal_id);
        for q in qsos {
            if q.journal_id.as_deref().unwrap_or("DEFAULT") == journal_id {
                self.register_qso_record(q);
            }
        }
    }

    pub fn rebuild_from_qsos(&mut self, qsos: &[QsoRecord]) {
        *self = Self::new();
        for q in qsos {
            self.register_qso_record(q);
        }
    }

    pub fn register_qso_record(&mut self, qso: &QsoRecord) {
        if let Some(ref scoped) = self.scoped_journal_id {
            let q_journal = qso.journal_id.as_deref().unwrap_or("DEFAULT");
            if q_journal != scoped {
                return;
            }
        }

        // Potwierdzenia honorowane przez ARRL/CQ/DARC (karta QSL lub LoTW — bez eQSL)
        let is_arrl_cq_confirmed = qso.qsl_rcvd == "Y" || qso.lotw_qsl_rcvd == "Y";
        // Potwierdzenia ogólne (w tym eQSL dla programów terenowych/lokalnych)
        let is_any_confirmed = is_arrl_cq_confirmed || qso.eqsl_qsl_rcvd == "Y";

        let wpx = crate::core::prefix::extract_wpx_prefix(&qso.callsign);
        if !wpx.is_empty() {
            self.details_wpx
                .entry(wpx.clone())
                .or_default()
                .push(AwardWorkedRecord {
                    key: wpx,
                    callsign: qso.callsign.clone(),
                    band: qso.band.clone(),
                    mode: qso.mode.clone(),
                    qso_date: qso.qso_date.clone(),
                    is_confirmed: is_arrl_cq_confirmed,
                });
        }

        if let Some(ref i) = qso.iota {
            let i_clean = i.trim().to_uppercase();
            if !i_clean.is_empty() {
                self.details_iota
                    .entry(i_clean.clone())
                    .or_default()
                    .push(AwardWorkedRecord {
                        key: i_clean,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_arrl_cq_confirmed,
                    });
            }
        }

        if is_vucc_eligible(&qso.band, qso.prop_mode.as_deref())
            && let Some(ref g) = qso.gridsquare
        {
            let g_clean = g.trim().to_uppercase();
            if g_clean.is_ascii() && g_clean.len() >= 4 {
                let grid4 = g_clean[..4].to_string();
                let band_key = vucc_band_key(&qso.band, qso.prop_mode.as_deref());
                self.worked_vucc_band
                    .insert((band_key.clone(), grid4.clone()));
                self.worked_vucc.insert(grid4.clone());
                self.details_vucc
                    .entry(format!("{band_key}:{grid4}"))
                    .or_default()
                    .push(AwardWorkedRecord {
                        key: grid4,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_arrl_cq_confirmed,
                    });
            }
        }

        if let Some(ref s) = qso.sota_ref {
            let s_clean = s.trim().to_uppercase();
            if !s_clean.is_empty() {
                self.details_sota
                    .entry(s_clean.clone())
                    .or_default()
                    .push(AwardWorkedRecord {
                        key: s_clean,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_any_confirmed,
                    });
            }
        }

        if let Some(ref p) = qso.pota_ref {
            for token in crate::core::award_refs::split_reference_list(p) {
                let p_clean = token.to_ascii_uppercase();
                self.details_pota
                    .entry(p_clean.clone())
                    .or_default()
                    .push(AwardWorkedRecord {
                        key: p_clean,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_any_confirmed,
                    });
            }
        }

        if let Some(ref pga) = qso.pga_ref {
            let pga_clean = pga.trim().to_uppercase();
            if !pga_clean.is_empty() {
                self.details_pga
                    .entry(pga_clean.clone())
                    .or_default()
                    .push(AwardWorkedRecord {
                        key: pga_clean,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_any_confirmed,
                    });
            }
        }

        // Detekcja i rejestracja referencji WWFF oraz RDA z dedykowanych pól i komentarza.
        // Ta sama referencja z kilku pól jednej łączności liczy się raz (szczegóły zakładek).
        let mut wwff_refs: Vec<String> = Vec::new();
        let mut rda_refs: Vec<String> = Vec::new();
        if let Some(ref wwff_field) = qso.wwff_ref {
            wwff_refs.extend(
                crate::core::award_refs::split_reference_list(wwff_field)
                    .into_iter()
                    .filter_map(normalize_wwff_ref),
            );
        }
        if let Some(ref comment) = qso.comment {
            wwff_refs.extend(extract_wwff_reference(comment));
            rda_refs.extend(extract_rda_reference(comment));
        }
        if let Some(ref pota) = qso.pota_ref {
            wwff_refs.extend(extract_wwff_reference(pota));
        }
        if let Some(ref state) = qso.state {
            rda_refs.extend(extract_rda_reference(state));
        }
        wwff_refs.sort_unstable();
        wwff_refs.dedup();
        rda_refs.sort_unstable();
        rda_refs.dedup();
        for wwff in wwff_refs {
            self.register_wwff(&wwff, is_any_confirmed);
            self.details_wwff
                .entry(wwff.clone())
                .or_default()
                .push(AwardWorkedRecord::of(qso, wwff, is_any_confirmed));
        }
        for rda in rda_refs {
            self.register_rda(&rda, is_any_confirmed);
            self.details_rda
                .entry(rda.clone())
                .or_default()
                .push(AwardWorkedRecord::of(qso, rda, is_any_confirmed));
        }

        if let Some(district) = extract_sp_district(&qso.callsign.to_uppercase()) {
            self.worked_sp_districts.insert(district.clone());
            if is_any_confirmed {
                self.confirmed_sp_districts.insert(district);
            }
        }

        let vucc_grid = if is_vucc_eligible(&qso.band, qso.prop_mode.as_deref()) {
            qso.gridsquare.as_deref()
        } else {
            None
        };

        self.register_qso_full(
            &qso.callsign,
            &qso.band,
            &qso.mode,
            qso.dxcc,
            qso.pga_ref.as_deref(),
            qso.cqz,
            qso.state.as_deref(),
            qso.continent.as_deref(),
            qso.iota.as_deref(),
            vucc_grid,
            qso.sota_ref.as_deref(),
            qso.pota_ref.as_deref(),
            is_arrl_cq_confirmed,
        );
    }

    pub fn register_qso(
        &mut self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
    ) {
        self.register_qso_full(
            call, band, mode, dxcc, pga, None, None, None, None, None, None, None, false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_qso_full(
        &mut self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
        cqz: Option<u32>,
        state: Option<&str>,
        continent: Option<&str>,
        iota: Option<&str>,
        gridsquare: Option<&str>,
        sota: Option<&str>,
        pota: Option<&str>,
        is_confirmed: bool,
    ) {
        let call = call.to_uppercase();
        let band = band.to_string();
        let mode = mode.to_uppercase();

        self.worked_calls
            .insert((call.clone(), band.clone(), mode.clone()));

        if let Some(dxcc_id) = dxcc {
            self.worked_dxcc_all.insert(dxcc_id);
            self.worked_dxcc_band.insert((dxcc_id, band.clone()));
            self.worked_dxcc_mode.insert((dxcc_id, mode));
            if is_confirmed {
                self.confirmed_dxcc.insert(dxcc_id);
            }
        }

        if let Some(z) = cqz
            && (1..=40).contains(&z)
        {
            self.worked_waz.insert(z);
            if is_confirmed {
                self.confirmed_waz.insert(z);
            }
        }

        if let Some(st) = state
            && let Some(mapped) = normalize_was_state(st, dxcc)
        {
            self.worked_was.insert(mapped.clone());
            if is_confirmed {
                self.confirmed_was.insert(mapped);
            }
        }

        if let Some(cont) = continent {
            let c_clean = cont.trim().to_uppercase();
            if CONTINENTS.contains(&c_clean.as_str()) {
                self.worked_wac.insert(c_clean.clone());
                if is_confirmed {
                    self.confirmed_wac.insert(c_clean);
                }
            }
        }

        if let Some(i) = iota {
            let i_clean = i.trim().to_uppercase();
            if !i_clean.is_empty() {
                self.worked_iota.insert(i_clean);
            }
        }

        if is_vucc_eligible(&band, None)
            && let Some(grid) = gridsquare
        {
            let g_clean = grid.trim().to_uppercase();
            if g_clean.is_ascii() && g_clean.len() >= 4 {
                let grid4 = g_clean[..4].to_string();
                let band_key = vucc_band_key(&band, None);
                self.worked_vucc_band.insert((band_key, grid4.clone()));
                self.worked_vucc.insert(grid4);
            }
        }

        if let Some(s) = sota {
            let s_clean = s.trim().to_uppercase();
            if !s_clean.is_empty() {
                self.worked_sota.insert(s_clean);
            }
        }

        if let Some(p) = pota {
            for token in crate::core::award_refs::split_reference_list(p) {
                self.worked_pota.insert(token.to_ascii_uppercase());
            }
        }

        if let Some(pga_code) = pga {
            let pga_clean = pga_code.trim().to_uppercase();
            if !pga_clean.is_empty() {
                self.worked_pga.insert(pga_clean);
            }
        }

        let pfx = crate::core::prefix::extract_wpx_prefix(&call);
        if !pfx.is_empty() {
            self.worked_wpx.insert(pfx);
        }

        if let Some(district) = extract_sp_district(&call) {
            self.worked_sp_districts.insert(district.clone());
            if is_confirmed {
                self.confirmed_sp_districts.insert(district);
            }
        }

        if let Some(wae_extra) = crate::core::contest_multipliers::detect_wae_entity(&call)
            && WAE_EUROPEAN_EXTRA_ENTITIES.contains(&wae_extra)
        {
            self.worked_wae_extra.insert(wae_extra.to_string());
            if is_confirmed {
                self.confirmed_wae_extra.insert(wae_extra.to_string());
            }
        } else if let Some(d) = dxcc
            && WAE_EUROPEAN_ENTITIES.contains(&d)
        {
            self.worked_wae.insert(d);
            if is_confirmed {
                self.confirmed_wae.insert(d);
            }
        }
    }

    /// Łączna liczba zaliczonych europejskich encji WAE (DXCC + 5 encji WAE-only).
    pub fn wae_worked_count(&self) -> usize {
        self.worked_wae.len() + self.worked_wae_extra.len()
    }

    /// Łączna liczba potwierdzonych europejskich encji WAE (DXCC + 5 encji WAE-only).
    pub fn wae_confirmed_count(&self) -> usize {
        self.confirmed_wae.len() + self.confirmed_wae_extra.len()
    }

    /// Rejestruje zaliczoną referencję programu WWFF (World Wide Flora and Fauna)
    pub fn register_wwff(&mut self, wwff: &str, is_confirmed: bool) {
        if let Some(clean) = normalize_wwff_ref(wwff) {
            self.worked_wwff.insert(clean.clone());
            if is_confirmed {
                self.confirmed_wwff.insert(clean);
            }
        }
    }

    /// Alias dla register_wwff
    pub fn register_wwff_reference(&mut self, wwff: &str, is_confirmed: bool) {
        self.register_wwff(wwff, is_confirmed);
    }

    /// Rejestruje zaliczoną referencję programu RDA (Russian Districts Award)
    pub fn register_rda(&mut self, rda: &str, is_confirmed: bool) {
        if let Some(clean) = normalize_rda_ref(rda) {
            self.worked_rda.insert(clean.clone());
            if is_confirmed {
                self.confirmed_rda.insert(clean);
            }
        }
    }

    /// Alias dla register_rda
    pub fn register_rda_reference(&mut self, rda: &str, is_confirmed: bool) {
        self.register_rda(rda, is_confirmed);
    }

    /// Rejestruje rekord QSO w silniku nagród (alias dla `register_qso_record`)
    pub fn ingest_qso(&mut self, qso: &QsoRecord) {
        self.register_qso_record(qso);
    }

    pub fn check_status(
        &self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
    ) -> QsoAwardStatus {
        self.check_status_full(call, band, mode, dxcc, pga, None, None, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn check_status_full(
        &self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
        cqz: Option<u32>,
        state: Option<&str>,
        continent: Option<&str>,
        iota: Option<&str>,
    ) -> QsoAwardStatus {
        let call = call.to_uppercase();
        let band = band.to_string();
        let mode = mode.to_uppercase();

        let is_worked_b4 = self
            .worked_calls
            .contains(&(call, band.clone(), mode.clone()));

        let (is_new_dxcc, is_new_band, is_new_mode) = match dxcc {
            Some(dxcc_id) => {
                let new_dxcc = !self.worked_dxcc_all.contains(&dxcc_id);
                let new_band = !self.worked_dxcc_band.contains(&(dxcc_id, band));
                let new_mode = !self.worked_dxcc_mode.contains(&(dxcc_id, mode));
                (new_dxcc, new_band, new_mode)
            }
            None => (false, false, false),
        };

        let is_new_pga = match pga {
            Some(code) => {
                let clean = code.trim().to_uppercase();
                !clean.is_empty() && !self.worked_pga.contains(&clean)
            }
            None => false,
        };

        let is_new_waz = match cqz {
            Some(z) => (1..=40).contains(&z) && !self.worked_waz.contains(&z),
            None => false,
        };

        let is_new_was = match state {
            Some(st) => normalize_was_state(st, dxcc)
                .is_some_and(|mapped| !self.worked_was.contains(&mapped)),
            None => false,
        };

        let is_new_wac = match continent {
            Some(c) => {
                let c_clean = c.trim().to_uppercase();
                CONTINENTS.contains(&c_clean.as_str()) && !self.worked_wac.contains(&c_clean)
            }
            None => false,
        };

        let is_new_iota = match iota {
            Some(i) => {
                let i_clean = i.trim().to_uppercase();
                !i_clean.is_empty() && !self.worked_iota.contains(&i_clean)
            }
            None => false,
        };

        QsoAwardStatus {
            is_worked_b4,
            is_new_dxcc,
            is_new_band,
            is_new_mode,
            is_new_pga,
            is_new_waz,
            is_new_was,
            is_new_wac,
            is_new_iota,
        }
    }

    pub fn get_polish_district(call: &str) -> Option<PolishDistrictInfo> {
        let (_, district) = parse_sp_call(call)?;

        let voivodeships: Vec<String> = match district {
            1 => vec!["Zachodniopomorskie"],
            2 => vec!["Kujawsko-Pomorskie", "Pomorskie"],
            3 => vec!["Wielkopolskie", "Lubuskie"],
            4 => vec!["Warmińsko-Mazurskie", "Podlaskie"],
            5 => vec!["Mazowieckie"],
            6 => vec!["Dolnośląskie", "Opolskie"],
            7 => vec!["Łódzkie", "Świętokrzyskie"],
            8 => vec!["Lubelskie", "Podkarpackie"],
            9 => vec!["Małopolskie", "Śląskie"],
            _ => vec!["Polska"],
        }
        .into_iter()
        .map(std::string::ToString::to_string)
        .collect();

        Some(PolishDistrictInfo {
            district,
            voivodeships,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// STAGE-V141 #6: szczegóły WWFF/RDA dla zakładek — referencja z kilku pól jednej
    /// łączności liczy się raz, a liczniki `worked_*` zostają bez zmian.
    #[test]
    fn v141_wwff_and_rda_details_count_each_qso_once() {
        let mut engine = AwardsEngine::new();
        engine.register_qso_record(&QsoRecord {
            callsign: "SP9WWF".to_string(),
            band: "40m".to_string(),
            mode: "SSB".to_string(),
            qso_date: "20261201".to_string(),
            wwff_ref: Some("spff-0001, SPFF-0002".to_string()),
            comment: Some("park SPFF-0001 today".to_string()),
            qsl_rcvd: "Y".to_string(),
            ..Default::default()
        });
        engine.register_qso_record(&QsoRecord {
            callsign: "UA3RDA".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261202".to_string(),
            state: Some("ma-01".to_string()),
            comment: Some("RDA MA-01".to_string()),
            ..Default::default()
        });

        assert_eq!(engine.worked_wwff.len(), 2);
        assert_eq!(
            engine.details_wwff["SPFF-0001"].len(),
            1,
            "one QSO, one record"
        );
        assert_eq!(engine.details_wwff["SPFF-0002"].len(), 1);
        assert!(engine.details_wwff["SPFF-0001"][0].is_confirmed);
        assert_eq!(engine.details_wwff["SPFF-0001"][0].callsign, "SP9WWF");
        assert_eq!(engine.worked_rda.len(), 1);
        assert_eq!(engine.details_rda["MA-01"].len(), 1);
        assert!(!engine.details_rda["MA-01"][0].is_confirmed);
        assert!(engine.confirmed_rda.is_empty());
    }

    #[test]
    fn awards_wwff_registers_worked_and_confirmed() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", false);
        assert!(engine.worked_wwff.contains("SPFF-0001"));
        assert!(!engine.confirmed_wwff.contains("SPFF-0001"));

        engine.register_wwff("SPFF-0001", true);
        assert!(engine.worked_wwff.contains("SPFF-0001"));
        assert!(engine.confirmed_wwff.contains("SPFF-0001"));
    }

    #[test]
    fn awards_wwff_validates_format() {
        assert!(is_valid_wwff_ref("SPFF-0001"));
        assert!(is_valid_wwff_ref("OKFF-0123"));
        assert!(is_valid_wwff_ref("KFF-1234"));
        assert!(!is_valid_wwff_ref("SPFF-1"));
        assert!(!is_valid_wwff_ref("INVALID"));
        assert!(!is_valid_wwff_ref(""));
    }

    #[test]
    fn awards_wwff_normalizes_reference() {
        assert_eq!(
            normalize_wwff_ref("  spff-0001  "),
            Some("SPFF-0001".to_string())
        );
        assert_eq!(
            normalize_wwff_ref("okff-0999"),
            Some("OKFF-0999".to_string())
        );
        assert_eq!(normalize_wwff_ref("not-wwff"), None);
    }

    #[test]
    fn awards_rda_registers_worked_and_confirmed() {
        let mut engine = AwardsEngine::new();
        engine.register_rda("MA-01", false);
        assert!(engine.worked_rda.contains("MA-01"));
        assert!(!engine.confirmed_rda.contains("MA-01"));

        engine.register_rda("MA-01", true);
        assert!(engine.worked_rda.contains("MA-01"));
        assert!(engine.confirmed_rda.contains("MA-01"));
    }

    #[test]
    fn awards_rda_validates_format() {
        assert!(is_valid_rda_ref("MA-01"));
        assert!(is_valid_rda_ref("MO-12"));
        assert!(!is_valid_rda_ref("M-01"));
        assert!(!is_valid_rda_ref("MA-1"));
        assert!(!is_valid_rda_ref("MA-001"));
        assert!(!is_valid_rda_ref(""));
    }

    #[test]
    fn awards_rda_normalizes_reference() {
        assert_eq!(normalize_rda_ref("  ma-01  "), Some("MA-01".to_string()));
        assert_eq!(normalize_rda_ref("mo-12"), Some("MO-12".to_string()));
        assert_eq!(normalize_rda_ref("invalid"), None);
    }

    #[test]
    fn awards_wwff_and_rda_deduplicate_entries() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", true);
        engine.register_wwff("SPFF-0001", true);
        assert_eq!(engine.worked_wwff.len(), 1);
        assert_eq!(engine.confirmed_wwff.len(), 1);

        engine.register_rda("MA-01", true);
        engine.register_rda("MA-01", true);
        assert_eq!(engine.worked_rda.len(), 1);
        assert_eq!(engine.confirmed_rda.len(), 1);
    }

    #[test]
    fn awards_rebuild_resets_wwff_and_rda_cleanly() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", true);
        engine.register_rda("MA-01", true);
        assert_eq!(engine.worked_wwff.len(), 1);
        assert_eq!(engine.worked_rda.len(), 1);

        engine.rebuild_from_qsos(&[]);
        assert!(engine.worked_wwff.is_empty());
        assert!(engine.confirmed_wwff.is_empty());
        assert!(engine.worked_rda.is_empty());
        assert!(engine.confirmed_rda.is_empty());
    }

    #[test]
    fn awards_delete_qso_recalculates_wwff_and_rda() {
        let mut qso1 = QsoRecord::default();
        qso1.callsign = "SP6INA".to_string();
        qso1.comment = Some("WWFF SPFF-0001".to_string());
        qso1.qsl_rcvd = "Y".to_string();

        let mut qso2 = QsoRecord::default();
        qso2.callsign = "RA1ABC".to_string();
        qso2.comment = Some("RDA MA-01".to_string());
        qso2.qsl_rcvd = "Y".to_string();

        let mut engine = AwardsEngine::new();
        engine.rebuild_from_qsos(&[qso1.clone(), qso2.clone()]);
        assert_eq!(engine.worked_wwff.len(), 1);
        assert_eq!(engine.worked_rda.len(), 1);

        // Usuwamy qso1 (pozostaje tylko qso2)
        engine.rebuild_from_qsos(&[qso2]);
        assert!(engine.worked_wwff.is_empty());
        assert_eq!(engine.worked_rda.len(), 1);
    }

    #[test]
    fn awards_scoped_journal_isolates_wwff_and_rda() {
        let mut qso_a = QsoRecord::default();
        qso_a.callsign = "SP6INA".to_string();
        qso_a.journal_id = Some("JOURNAL_A".to_string());
        qso_a.comment = Some("SPFF-0001".to_string());
        qso_a.qsl_rcvd = "Y".to_string();

        let mut qso_b = QsoRecord::default();
        qso_b.callsign = "RA1ABC".to_string();
        qso_b.journal_id = Some("JOURNAL_B".to_string());
        qso_b.comment = Some("MA-01".to_string());
        qso_b.qsl_rcvd = "Y".to_string();

        let mut engine_a = AwardsEngine::new();
        engine_a.rebuild_for_journal("JOURNAL_A", &[qso_a.clone(), qso_b.clone()]);
        assert!(engine_a.worked_wwff.contains("SPFF-0001"));
        assert!(!engine_a.worked_rda.contains("MA-01"));

        // Próba bezpośredniej rejestracji QSO z innego dziennika powinna być zignorowana
        engine_a.register_qso_record(&qso_b);
        assert!(!engine_a.worked_rda.contains("MA-01"));
    }

    #[test]
    fn test_award_status_tracking() {
        let mut engine = AwardsEngine::new();

        let st = engine.check_status("SP6INA", "20m", "CW", Some(269), Some("WR01"));
        assert!(!st.is_worked_b4);
        assert!(st.is_new_dxcc);
        assert!(st.is_new_band);
        assert!(st.is_new_pga);

        engine.register_qso("SP6INA", "20m", "CW", Some(269), Some("WR01"));

        let st2 = engine.check_status("SP6INA", "20m", "CW", Some(269), Some("WR01"));
        assert!(st2.is_worked_b4);
        assert!(!st2.is_new_dxcc);
        assert!(!st2.is_new_pga);

        let st3 = engine.check_status("SP6INA", "40m", "CW", Some(269), None);
        assert!(!st3.is_worked_b4);
        assert!(!st3.is_new_dxcc);
        assert!(st3.is_new_band);
    }

    #[test]
    fn test_polish_district() {
        let d6 = AwardsEngine::get_polish_district("SP6INA").unwrap();
        assert_eq!(d6.district, 6);
        assert!(d6.voivodeships.iter().any(|v| v == "Dolnośląskie"));

        let d5 = AwardsEngine::get_polish_district("SQ5ABC").unwrap();
        assert_eq!(d5.district, 5);
        assert!(d5.voivodeships.iter().any(|v| v == "Mazowieckie"));

        let d1 = AwardsEngine::get_polish_district("SP6INA/1").unwrap();
        assert_eq!(d1.district, 1);
        assert!(d1.voivodeships.iter().any(|v| v == "Zachodniopomorskie"));
    }

    #[test]
    fn test_atno_and_dupe_detection() {
        let mut engine = AwardsEngine::new();

        // Nowy kraj DXCC -> ATNO (All Time New One)
        let atno = engine.check_status("K1ABC", "20m", "SSB", Some(291), None);
        assert!(atno.is_new_dxcc);
        assert!(!atno.is_worked_b4);

        engine.register_qso("K1ABC", "20m", "SSB", Some(291), None);

        // Ten sam znak + pasmo + emisja -> dupe
        let dupe = engine.check_status("K1ABC", "20m", "SSB", Some(291), None);
        assert!(dupe.is_worked_b4);
        assert!(!dupe.is_new_dxcc);
        assert!(!dupe.is_new_band);
        assert!(!dupe.is_new_mode);

        // Ten sam kraj i pasmo, ale inna emisja -> nie dupe, nowa emisja
        let new_mode = engine.check_status("K1ABC", "20m", "FT8", Some(291), None);
        assert!(!new_mode.is_worked_b4);
        assert!(!new_mode.is_new_dxcc);
        assert!(new_mode.is_new_mode);
    }

    #[test]
    fn test_invalid_waz_zone_ignored() {
        let engine = AwardsEngine::new();
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, Some(0), None, None, None)
                .is_new_waz
        );
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, Some(41), None, None, None)
                .is_new_waz
        );
        assert!(
            engine
                .check_status_full("X", "20m", "SSB", None, None, Some(15), None, None, None)
                .is_new_waz
        );
    }

    #[test]
    fn test_invalid_state_and_continent_ignored() {
        let engine = AwardsEngine::new();
        assert!(
            !engine
                .check_status_full(
                    "X",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("ZZ"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            !engine
                .check_status_full(
                    "X",
                    "20m",
                    "SSB",
                    Some(269),
                    None,
                    None,
                    Some("CA"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            engine
                .check_status_full(
                    "W1AW",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("CA"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            engine
                .check_status_full(
                    "W3DC",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("DC"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, None, None, Some("XX"), None)
                .is_new_wac
        );
        assert!(
            !engine
                .check_status_full(
                    "KC4AAA",
                    "20m",
                    "SSB",
                    None,
                    None,
                    None,
                    None,
                    Some("AN"),
                    None
                )
                .is_new_wac
        );
        assert!(
            engine
                .check_status_full("X", "20m", "SSB", None, None, None, None, Some("EU"), None)
                .is_new_wac
        );
    }

    #[test]
    fn awards_rules_wwff_vucc_was_wac_eqsl_wae_and_pota_list() {
        let mut engine = AwardsEngine::new();

        // 1. WWFF z dedykowanego pola wwff_ref
        let mut q_wwff = QsoRecord::new("SP6FF", "40m", "CW");
        q_wwff.wwff_ref = Some("SPFF-0123".to_string());
        q_wwff.eqsl_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_wwff);
        assert!(engine.worked_wwff.contains("SPFF-0123"));
        assert!(engine.confirmed_wwff.contains("SPFF-0123"));

        // 2. VUCC: 20m HF ignorowane; 6m i SAT zaliczane per pasmo
        let mut q_hf = QsoRecord::new("DL1ABC", "20m", "FT8");
        q_hf.gridsquare = Some("JO62AA".to_string());
        engine.register_qso_record(&q_hf);
        assert!(!engine.worked_vucc.contains("JO62"));

        let mut q_6m = QsoRecord::new("DL1VHF", "6m", "FT8");
        q_6m.gridsquare = Some("JO62AA".to_string());
        engine.register_qso_record(&q_6m);
        assert!(engine.worked_vucc.contains("JO62"));
        assert!(
            engine
                .worked_vucc_band
                .contains(&("6m".to_string(), "JO62".to_string()))
        );

        let mut q_sat = QsoRecord::new("G0SAT", "20m", "SSB");
        q_sat.prop_mode = Some("SAT".to_string());
        q_sat.gridsquare = Some("IO91VL".to_string());
        engine.register_qso_record(&q_sat);
        assert!(
            engine
                .worked_vucc_band
                .contains(&("SAT".to_string(), "IO91".to_string()))
        );

        // 3. WAS: wymaga DXCC 291/6/110, mapuje DC -> MD
        let mut q_non_us = QsoRecord::new("VE3ABC", "20m", "CW");
        q_non_us.dxcc = Some(1);
        q_non_us.state = Some("CA".to_string());
        engine.register_qso_record(&q_non_us);
        assert!(!engine.worked_was.contains("CA"));

        let mut q_dc = QsoRecord::new("W3DC", "20m", "CW");
        q_dc.dxcc = Some(291);
        q_dc.state = Some("DC".to_string());
        q_dc.lotw_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_dc);
        assert!(engine.worked_was.contains("MD"));
        assert!(engine.confirmed_was.contains("MD"));

        // 4. WAC: AN nie należy do 6 kontynentów WAC
        let mut q_an = QsoRecord::new("DP0GVN", "20m", "CW");
        q_an.continent = Some("AN".to_string());
        engine.register_qso_record(&q_an);
        assert!(!engine.worked_wac.contains("AN"));

        // 5. eQSL nie potwierdza DXCC/WAZ/WAS/WAC, ale potwierdza programy ogólne (np. POTA/WWFF)
        let mut q_eqsl = QsoRecord::new("JA1EQSL", "20m", "FT8");
        q_eqsl.dxcc = Some(339);
        q_eqsl.cqz = Some(25);
        q_eqsl.continent = Some("AS".to_string());
        q_eqsl.eqsl_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_eqsl);
        assert!(engine.worked_dxcc_all.contains(&339));
        assert!(!engine.confirmed_dxcc.contains(&339));
        assert!(!engine.confirmed_waz.contains(&25));
        assert!(!engine.confirmed_wac.contains("AS"));

        // 6. WAE: 5 europejskich encji WAE-only (IT9, TA1, 4U1V, GM/S, JW/B)
        let mut q_it9 = QsoRecord::new("IT9ABC", "20m", "CW");
        q_it9.dxcc = Some(248);
        q_it9.lotw_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_it9);
        assert!(engine.worked_wae_extra.contains("IT9"));
        assert!(engine.confirmed_wae_extra.contains("IT9"));

        let mut q_ta1 = QsoRecord::new("TA1XYZ", "20m", "SSB");
        q_ta1.dxcc = Some(390);
        engine.register_qso_record(&q_ta1);
        assert!(engine.worked_wae_extra.contains("TA1"));

        // 7. POTARefList (wiele parków po przecinku)
        let mut q_pota = QsoRecord::new("K1POTA", "20m", "CW");
        q_pota.pota_ref = Some("US-0001, US-0002".to_string());
        engine.register_qso_record(&q_pota);
        assert!(engine.worked_pota.contains("US-0001"));
        assert!(engine.worked_pota.contains("US-0002"));
        assert!(engine.details_pota.contains_key("US-0001"));
        assert!(engine.details_pota.contains_key("US-0002"));
    }
}
