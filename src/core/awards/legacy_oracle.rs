// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wyrocznia testów `v1.5.0` #6: **dosłowna kopia** `AwardsEngine` sprzed liczników (zbiory i
//! listy szczegółów, `HEAD` `a888d47`), tylko do porównań w testach — nie jest kompilowana
//! poza `cfg(test)`. Reguły zmienione w `v1.6.0` (RDA tylko dla krajów programu, kwadraty z
//! `VUCC_GRIDS`) są tu zapisane osobno od silnika.
#![allow(dead_code, clippy::all, clippy::pedantic)]

use super::{
    CONTINENTS, QsoAwardStatus, WAE_EUROPEAN_ENTITIES, WAE_EUROPEAN_EXTRA_ENTITIES,
    extract_sp_district, extract_wwff_reference, is_vucc_eligible, normalize_rda_ref,
    normalize_was_state, normalize_wwff_ref,
};
use crate::core::qso::QsoRecord;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Rejony pierwszego pola, które jakiś ma; poza Rosją żadne.
fn legacy_rda(qso: &QsoRecord) -> Vec<String> {
    if ![Some(15), Some(54), Some(61), Some(126), Some(151)].contains(&qso.dxcc) {
        return Vec::new();
    }
    for field in [&qso.cnty, &qso.comment, &qso.state] {
        let mut found = Vec::new();
        for word in field.as_deref().unwrap_or("").split([' ', ',', ';', ':']) {
            found.extend(normalize_rda_ref(word));
        }
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

/// Kwadraty łączności: własny lokator stacji i lista z granicy kwadratów.
fn legacy_squares(qso: &QsoRecord) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let listed = qso.vucc_grids.as_deref().unwrap_or("").split(',');
    for text in listed.chain(qso.gridsquare.as_deref()) {
        let c: Vec<char> = text.trim().to_uppercase().chars().take(4).collect();
        if let [a, b, d, e] = c[..]
            && ('A'..='R').contains(&a)
            && ('A'..='R').contains(&b)
            && d.is_ascii_digit()
            && e.is_ascii_digit()
        {
            let square = String::from_iter(c);
            if !found.contains(&square) {
                found.push(square);
            }
        }
    }
    found
}

fn vucc_band_key(band: &str, prop_mode: Option<&str>) -> String {
    if prop_mode.is_some_and(|p| p.trim().eq_ignore_ascii_case("SAT")) {
        "SAT".to_string()
    } else {
        band.trim().to_ascii_lowercase()
    }
}

/// Silnik śledzenia postępu dyplomowego (krajowego i międzynarodowego)
pub struct LegacyAwards {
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
    pub details_wpx: std::collections::HashMap<String, Vec<LegacyRecord>>,
    pub details_iota: std::collections::HashMap<String, Vec<LegacyRecord>>,
    pub details_vucc: std::collections::HashMap<String, Vec<LegacyRecord>>,
    pub details_sota: std::collections::HashMap<String, Vec<LegacyRecord>>,
    pub details_pota: std::collections::HashMap<String, Vec<LegacyRecord>>,
    pub details_pga: std::collections::HashMap<String, Vec<LegacyRecord>>,
    /// Łączności per referencja WWFF (zakładka WWFF, STAGE-V141 #6).
    pub details_wwff: std::collections::HashMap<String, Vec<LegacyRecord>>,
    /// Łączności per referencja RDA (zakładka RDA, STAGE-V141 #6).
    pub details_rda: std::collections::HashMap<String, Vec<LegacyRecord>>,
}

/// Szczegółowy rekord zaliczonej łączności dla dyplomów z zakładki "Inne"
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LegacyRecord {
    pub key: String, // np. "SP6", "EU-001", "JO81", "WR01", "SP/SZ-001", "SP-0001"
    pub callsign: String,
    pub band: String,
    pub mode: String,
    pub qso_date: String,
    pub is_confirmed: bool,
}

impl LegacyRecord {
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

impl Default for LegacyAwards {
    fn default() -> Self {
        Self::new()
    }
}

impl LegacyAwards {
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
                .push(LegacyRecord {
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
                    .push(LegacyRecord {
                        key: i_clean,
                        callsign: qso.callsign.clone(),
                        band: qso.band.clone(),
                        mode: qso.mode.clone(),
                        qso_date: qso.qso_date.clone(),
                        is_confirmed: is_arrl_cq_confirmed,
                    });
            }
        }

        if is_vucc_eligible(&qso.band, qso.prop_mode.as_deref()) {
            for grid4 in legacy_squares(qso) {
                let band_key = vucc_band_key(&qso.band, qso.prop_mode.as_deref());
                self.worked_vucc_band
                    .insert((band_key.clone(), grid4.clone()));
                self.worked_vucc.insert(grid4.clone());
                self.details_vucc
                    .entry(format!("{band_key}:{grid4}"))
                    .or_default()
                    .push(LegacyRecord {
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
                    .push(LegacyRecord {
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
                let p_clean = crate::core::award_refs::park_of(token).to_ascii_uppercase();
                self.details_pota
                    .entry(p_clean.clone())
                    .or_default()
                    .push(LegacyRecord {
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
                    .push(LegacyRecord {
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
        }
        if let Some(ref pota) = qso.pota_ref {
            wwff_refs.extend(extract_wwff_reference(pota));
        }
        rda_refs.extend(legacy_rda(qso));
        wwff_refs.sort_unstable();
        wwff_refs.dedup();
        rda_refs.sort_unstable();
        rda_refs.dedup();
        for wwff in wwff_refs {
            self.register_wwff(&wwff, is_any_confirmed);
            self.details_wwff
                .entry(wwff.clone())
                .or_default()
                .push(LegacyRecord::of(qso, wwff, is_any_confirmed));
        }
        for rda in rda_refs {
            self.register_rda(&rda, is_any_confirmed);
            self.details_rda
                .entry(rda.clone())
                .or_default()
                .push(LegacyRecord::of(qso, rda, is_any_confirmed));
        }

        if let Some(district) = extract_sp_district(&qso.callsign.to_uppercase()) {
            self.worked_sp_districts.insert(district.clone());
            if is_any_confirmed {
                self.confirmed_sp_districts.insert(district);
            }
        }

        // Kwadraty są już policzone wyżej.
        let vucc_grid = None;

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
                let park = crate::core::award_refs::park_of(token);
                self.worked_pota.insert(park.to_ascii_uppercase());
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
}
