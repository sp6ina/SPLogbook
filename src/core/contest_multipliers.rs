// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zweryfikowane tabele mnożników regionalnych i podmiotów WAE dla regulaminów zawodów.

use crate::core::prefix::PrefixMatcher;
use crate::core::qso::QsoRecord;
use crate::core::reference::cty::CtyMatch;
use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

/// 6 dodatkowych podmiotów WAE poza standardową listą DXCC (CQ WW, CQ WW RTTY, CQ 160m, Ukrainian DX).
pub const WAE_EXTRA_ENTITIES: &[&str] = &["4U1V", "GM/S", "IG9", "IT9", "JW/B", "TA1"];

/// 48 kontynentalnych stanów USA + District of Columbia (`AK` i `HI` są liczone jako kraje DX `KL7`/`KH6`).
pub const US_CONTIGUOUS_STATES_AND_DC: &[&str] = &[
    "AL", "AR", "AZ", "CA", "CO", "CT", "DC", "DE", "FL", "GA", "IA", "ID", "IL", "IN", "KS", "KY",
    "LA", "MA", "MD", "ME", "MI", "MN", "MO", "MS", "MT", "NC", "ND", "NE", "NH", "NJ", "NM", "NV",
    "NY", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VA", "VT", "WA", "WI", "WV",
    "WY",
];

/// 14 kanadyjskich prowincji / obszarów VE (ARRL DX, CQ WW RTTY, CQ 160m).
pub const VE_PROVINCES: &[&str] = &[
    "AB", "BC", "LB", "MB", "NB", "NL", "NS", "NT", "NU", "ON", "PE", "QC", "SK", "YT",
];

/// 27 obwodów Ukrainy (Ukrainian DX Contest).
pub const UKRAINIAN_OBLASTS: &[&str] = &[
    "CH", "CN", "CR", "DN", "DO", "HA", "HE", "HM", "IF", "KI", "KO", "KR", "KV", "LU", "LV", "NI",
    "OD", "PO", "RI", "SL", "SU", "TE", "VI", "VO", "ZA", "ZH", "ZP",
];

/// 52 prowincje Hiszpanii (King of Spain DX Contest).
pub const SPANISH_PROVINCES: &[&str] = &[
    "A", "AB", "AL", "AV", "B", "BA", "BI", "BU", "C", "CA", "CC", "CE", "CO", "CR", "CS", "CU",
    "GC", "GI", "GR", "GU", "H", "HU", "IB", "J", "L", "LE", "LO", "LU", "M", "MA", "ML", "MU",
    "NA", "O", "OU", "P", "PO", "S", "SA", "SE", "SG", "SO", "SS", "T", "TE", "TF", "TO", "V",
    "VA", "VI", "Z", "ZA",
];

/// 26 kantonów Szwajcarii (Helvetia Contest).
pub const SWISS_CANTONS: &[&str] = &[
    "AG", "AI", "AR", "BE", "BL", "BS", "FR", "GE", "GL", "GR", "JU", "LU", "NE", "NW", "OW", "SG",
    "SH", "SO", "SZ", "TG", "TI", "UR", "VD", "VS", "ZG", "ZH",
];

/// 26 liter dystryktów DOK w Worked All Germany (24 dystrykty DARC A..I, K..Y w tym Q=Saarland + Z VFDB + J specjalne).
pub const WAG_DOK_DISTRICTS: &[char] = &[
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S',
    'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
];

/// Normalizuje kod stanu USA (48 stanów kontynentalnych + `DC`; jawnie odrzuca `AK` i `HI`).
pub fn normalize_us_state(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_uppercase();
    US_CONTIGUOUS_STATES_AND_DC
        .iter()
        .copied()
        .find(|&code| code == token)
}

/// Normalizuje kod prowincji / obszaru Kanady VE (14 kodów) wraz z oficjalnymi aliasami.
/// `MAR` jest celowo odrzucane (nie jest łączone z `NB`/`NS`/`PE`).
pub fn normalize_ve_province(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_uppercase();
    match token.as_str() {
        "AB" | "VE6" => Some("AB"),
        "BC" | "VE7" => Some("BC"),
        "LB" | "LAB" | "VO2" => Some("LB"),
        "MB" | "VE4" => Some("MB"),
        "NB" | "VE9" => Some("NB"),
        "NL" | "NF" | "VO1" => Some("NL"),
        "NS" | "VE1" => Some("NS"),
        "NT" | "NWT" | "VE8" => Some("NT"),
        "NU" | "VY0" => Some("NU"),
        "ON" | "VE3" => Some("ON"),
        "PE" | "PEI" | "VY2" => Some("PE"),
        "QC" | "PQ" | "QUE" | "VE2" => Some("QC"),
        "SK" | "VE5" => Some("SK"),
        "YT" | "YUK" | "VY1" => Some("YT"),
        _ => None,
    }
}

/// Normalizuje mnożnik US (49) lub VE (14).
pub fn normalize_us_ve_mult(raw: &str) -> Option<&'static str> {
    normalize_us_state(raw).or_else(|| normalize_ve_province(raw))
}

/// Normalizuje kod obwodu Ukrainy (27 kodów).
pub fn normalize_ur_oblast(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_uppercase();
    UKRAINIAN_OBLASTS
        .iter()
        .copied()
        .find(|&code| code == token)
}

/// Normalizuje kod prowincji Hiszpanii (52 kody).
pub fn normalize_ea_province(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_uppercase();
    SPANISH_PROVINCES
        .iter()
        .copied()
        .find(|&code| code == token)
}

/// Normalizuje kod kantonu Szwajcarii (26 kodów).
pub fn normalize_hb_canton(raw: &str) -> Option<&'static str> {
    let token = raw.trim().to_ascii_uppercase();
    SWISS_CANTONS.iter().copied().find(|&code| code == token)
}

/// Ekstrahuje pierwszą literę dystryktu DOK dla Worked All Germany (`A..I, K..P, R..Y, Z, J`).
/// Dla Sonder-DOK zaczynających się od cyfry (np. `50WAG`) bierze pierwszą literę ASCII.
/// Jawnie odrzuca `NM` (non-member daje ważne QSO punktowe, ale 0 mnożników).
pub fn extract_wag_dok_district(raw: &str) -> Option<char> {
    let token = raw.trim().to_ascii_uppercase();
    if token.is_empty() || token == "NM" {
        return None;
    }
    if token.len() < 2 || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let first = token.chars().find(char::is_ascii_alphabetic)?;
    if WAG_DOK_DISTRICTS.contains(&first) {
        Some(first)
    } else {
        None
    }
}

/// Normalizuje dopasowanie z `cty.rs` (`CtyMatch`) do jednej z 6 dodatkowych encji WAE.
pub fn wae_entity_from_cty_match(m: &CtyMatch) -> Option<&'static str> {
    if !m.wae_only {
        return None;
    }
    normalize_wae_primary(&m.primary_prefix)
}

/// Normalizuje prefiks główny encji WAE (z lub bez wiodącego `*`) do kanonicznego kodu z [`WAE_EXTRA_ENTITIES`].
pub fn normalize_wae_primary(primary: &str) -> Option<&'static str> {
    let norm = primary.trim().trim_start_matches('*').to_ascii_uppercase();
    match norm.as_str() {
        "4U1V" => Some("4U1V"),
        "GM/S" => Some("GM/S"),
        "IG9" | "IH9" => Some("IG9"),
        "IT9" => Some("IT9"),
        "JW/B" => Some("JW/B"),
        "TA1" => Some("TA1"),
        _ => None,
    }
}

/// Wykrywa jedną z 6 dodatkowych encji WAE z preferencją dopasowania z `cty.dat`
/// (`CtyMatch.wae_only`), a przy jego braku z bezpiecznego dopasowania prefiksów.
pub fn detect_wae_entity_with_cty(
    callsign: &str,
    cty: Option<&crate::core::reference::cty::CtyData>,
) -> Option<&'static str> {
    let upper = callsign.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    if let Some(db) = cty
        && let Some(m) = db.resolve(&upper, &upper)
    {
        return wae_entity_from_cty_match(&m);
    }
    detect_wae_entity(&upper)
}

/// Znaki wymienione w plikach krajów z osobna, dla których sam prefiks daje zły wynik, i ich
/// encja WAE (`None`: zwykły kraj).
static WAE_CALLS: LazyLock<RwLock<HashMap<String, Option<&'static str>>>> =
    LazyLock::new(RwLock::default);

/// Przyjmuje wyjątki z wczytanych plików krajów.
pub fn set_wae_calls(cty: Option<&crate::core::reference::cty::CtyData>) {
    let calls = cty.map(listed_wae_calls).unwrap_or_default();
    *WAE_CALLS.write().unwrap_or_else(PoisonError::into_inner) = calls;
}

fn listed_wae_calls(
    cty: &crate::core::reference::cty::CtyData,
) -> HashMap<String, Option<&'static str>> {
    let listed = cty.exact_calls().into_iter();
    let calls = listed.map(|m| (wae_entity_from_cty_match(&m), m.matched));
    let calls = calls.filter(|(entity, call)| *entity != wae_entity_by_prefix(call));
    calls.map(|(entity, call)| (call, entity)).collect()
}

/// Wykrywa jedną z 6 dodatkowych encji WAE na podstawie znaku wywoławczego QSO.
/// Używane w zawodach obsługujących listę WAE (CQ WW, CQ WW RTTY, CQ 160m, Ukrainian DX).
/// Stacje wymienione w plikach krajów z osobna mają pierwszeństwo przed regułą prefiksu.
pub fn detect_wae_entity(callsign: &str) -> Option<&'static str> {
    let listed = WAE_CALLS.read().unwrap_or_else(PoisonError::into_inner);
    wae_entity_with(callsign, &listed)
}

fn wae_entity_with(
    callsign: &str,
    listed: &HashMap<String, Option<&'static str>>,
) -> Option<&'static str> {
    // `IT9ABC/MM` pracuje z morza, nie z Sycylii.
    if is_outside_countries(callsign) {
        return None;
    }
    let upper = callsign.trim().to_ascii_uppercase();
    let base = PrefixMatcher::strip_operational_suffixes(&upper);
    match listed.get(&upper).or_else(|| listed.get(base)) {
        Some(entity) => *entity,
        None => wae_entity_by_prefix(&upper),
    }
}

fn wae_entity_by_prefix(callsign: &str) -> Option<&'static str> {
    let upper = callsign.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    // `IO9Y`, `IP9P` i `IY9A` pracowały z Lampedusy albo Pantellerii (Big CTY 2026-11).
    let base = PrefixMatcher::strip_operational_suffixes(&upper);
    if matches!(base, "IO9Y" | "IP9P" | "IY9A") {
        return Some("IG9");
    }
    // Jawne znaczniki łamane — tylko pełny token `GM/S`, nigdy prefiks `GM/SP6...`
    if upper == "GM/S"
        || upper.starts_with("GM/S/")
        || upper.ends_with("/GM/S")
        || upper.starts_with("GZ")
        || upper.starts_with("MZ")
    {
        return Some("GM/S");
    }
    if upper == "JW/B"
        || upper.starts_with("JW/B/")
        || upper.ends_with("/JW/B")
        || upper == "JW7QIA"
    {
        return Some("JW/B");
    }
    if upper == "4U1V"
        || upper.starts_with("4U1VIC")
        || upper.starts_with("4U1V/")
        || upper.ends_with("/4U1V")
    {
        return Some("4U1V");
    }
    for part in upper.split('/') {
        if part.starts_with("IG9") || part.starts_with("IH9") {
            return Some("IG9");
        }
        if part.starts_with("IT9")
            || part.starts_with("IB9")
            || part.starts_with("ID9")
            || part.starts_with("IE9")
            || part.starts_with("IF9")
            || part.starts_with("II9")
            || part.starts_with("IJ9")
            || part.starts_with("IO9")
            || part.starts_with("IP9")
            || part.starts_with("IQ9")
            || part.starts_with("IR9")
            || part.starts_with("IU9")
            || part.starts_with("IW9")
            || part.starts_with("IY9")
        {
            return Some("IT9");
        }
        if part.starts_with("TA1")
            || part.starts_with("TB1")
            || part.starts_with("TC1")
            || part.starts_with("YM1")
        {
            return Some("TA1");
        }
    }
    None
}

/// Czy znak ma podany sufiks, także przed innym (`DL1ABC/MM/QRP`). Pierwsza część znaku to nie
/// sufiks: `MM/DL1ABC` pracuje ze Szkocji.
fn has_suffix(callsign: &str, suffix: &str) -> bool {
    let mut parts = callsign.trim().split('/').skip(1);
    parts.any(|part| part.eq_ignore_ascii_case(suffix))
}

/// Czy stacja pracuje z pokładu statku na morzu (`/MM`).
pub fn is_maritime_mobile(callsign: &str) -> bool {
    has_suffix(callsign, "MM")
}

/// Czy stacja pracuje z morza (`/MM`) albo z powietrza (`/AM`), a więc nie z kraju swojego znaku.
pub fn is_outside_countries(callsign: &str) -> bool {
    is_maritime_mobile(callsign) || has_suffix(callsign, "AM")
}

/// Zwraca klucz mnożnika krajowego DXCC (lub `WAE:<encja>` gdy `include_wae == true` i znak należy do 6 dodatkowych encji WAE).
/// W zawodach bez WAE (`include_wae == false`) zachowuje czyste DXCC (`D<kod>`).
pub fn country_mult_key(q: &QsoRecord, include_wae: bool) -> Option<String> {
    if include_wae && let Some(wae) = detect_wae_entity(&q.callsign) {
        return Some(format!("WAE:{wae}"));
    }
    q.dxcc.filter(|&d| d > 0).map(|d| format!("D{d}"))
}

/// Czy kod DXCC należy do kontynentalnego USA (291) lub Kanady (1).
/// Hawaje (`KH6` = 110) i Alaska (`KL7` = 6) są celowo traktowane jako DX.
pub const fn is_w_ve_dxcc(dxcc: u32) -> bool {
    dxcc == 291 || dxcc == 1
}

/// Czy stacja QSO jest stacją W/VE (kontynentalne USA = 291 lub Kanada = 1; bez KH6/KL7).
pub fn is_w_ve_station(q: &QsoRecord) -> bool {
    if let Some(d) = q.dxcc.filter(|&d| d > 0) {
        return is_w_ve_dxcc(d);
    }
    let upper = q.callsign.trim().to_ascii_uppercase();
    if upper.starts_with("KH")
        || upper.starts_with("KL")
        || upper.starts_with("KP")
        || upper.starts_with("WH")
        || upper.starts_with("WL")
        || upper.starts_with("WP")
        || upper.starts_with("AH")
        || upper.starts_with("AL")
        || upper.starts_with("NH")
        || upper.starts_with("NL")
    {
        return false;
    }
    let pfx = crate::core::prefix::extract_wpx_prefix(&upper);
    pfx.starts_with('K')
        || pfx.starts_with('N')
        || pfx.starts_with('W')
        || pfx.starts_with("AA")
        || pfx.starts_with("AB")
        || pfx.starts_with("AC")
        || pfx.starts_with("AD")
        || pfx.starts_with("AE")
        || pfx.starts_with("AF")
        || pfx.starts_with("AG")
        || pfx.starts_with("AI")
        || pfx.starts_with("AJ")
        || pfx.starts_with("AK")
        || pfx.starts_with("VA")
        || pfx.starts_with("VE")
        || pfx.starts_with("VO")
        || pfx.starts_with("VY")
        || pfx.starts_with("CY")
        || pfx.starts_with("CJ")
        || pfx.starts_with("CK")
        || pfx.starts_with("CF")
        || pfx.starts_with("CG")
        || pfx.starts_with("CH")
        || pfx.starts_with("CI")
        || pfx.starts_with("VB")
        || pfx.starts_with("VC")
        || pfx.starts_with("VD")
        || pfx.starts_with("VF")
        || pfx.starts_with("VG")
        || pfx.starts_with("VX")
        || pfx.starts_with("XJ")
        || pfx.starts_with("XK")
        || pfx.starts_with("XL")
        || pfx.starts_with("XM")
        || pfx.starts_with("XN")
        || pfx.starts_with("XO")
}

/// Ekstrahuje token wymiany regionalnej z `srx_string` lub `state` przy użyciu podanej funkcji normalizującej.
/// `state_counts`: pole `STATE` jest wymianą tylko u stacji kraju, w którym ADIF zapisuje w nim
/// stan, prowincję albo kanton. DOK nigdy nie stoi w `STATE`.
pub fn extract_exchange_token<T>(
    q: &QsoRecord,
    state_counts: bool,
    normalizer: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    if let Some(srx) = &q.srx_string {
        for word in srx.split_whitespace() {
            if let Some(val) = normalizer(word) {
                return Some(val);
            }
        }
        if let Some(val) = normalizer(srx) {
            return Some(val);
        }
    }
    if let Some(state) = q.state.as_ref().filter(|_| state_counts) {
        for word in state.split_whitespace() {
            if let Some(val) = normalizer(word) {
                return Some(val);
            }
        }
        if let Some(val) = normalizer(state) {
            return Some(val);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wae_detection_handles_sicily_iw9_iu9_and_does_not_misclassify_gm_portable() {
        assert_eq!(detect_wae_entity("IW9ABC"), Some("IT9"));
        assert_eq!(detect_wae_entity("IU9XYZ"), Some("IT9"));
        assert_eq!(detect_wae_entity("GM/SP6INA"), None);
        assert_eq!(detect_wae_entity("GM/S"), Some("GM/S"));
        assert_eq!(detect_wae_entity("GZ0ABC"), Some("GM/S"));
    }

    /// `D-05-MED-10`: IC9 nie leży na Sycylii, a trzy stacje IO9/IP9/IY9 pracowały z Afryki.
    #[test]
    fn v160_7b_sicily_has_its_own_prefixes() {
        for sicily in ["IJ9ABC", "IP9ABC", "IT9ABC", "IO9ABC"] {
            assert_eq!(detect_wae_entity(sicily), Some("IT9"), "{sicily}");
        }
        assert_eq!(detect_wae_entity("IC9ABC"), None);
        for african in ["IO9Y", "IP9P/P", "IY9A", "IH9ABC"] {
            assert_eq!(detect_wae_entity(african), Some("IG9"), "{african}");
        }
        for away in ["IT9ABC/MM", "IT9ABC/AM"] {
            assert_eq!(detect_wae_entity(away), None, "{away}");
        }
    }

    /// `D-05-MED-07`: `STATE` innego kraju nie jest wymianą.
    #[test]
    fn v160_7b_the_state_of_another_country_is_not_an_exchange() {
        let mut q = QsoRecord::new("K1ABC", "20m", "CW");
        q.state = Some("NE".to_string());
        q.srx_string = Some("001".to_string());
        assert_eq!(extract_exchange_token(&q, false, normalize_hb_canton), None);
        assert_eq!(
            extract_exchange_token(&q, true, normalize_us_ve_mult),
            Some("NE")
        );
    }

    /// `D-05-MED-10`: stacja wymieniona w `cty.dat` ma pierwszeństwo przed regułą prefiksu.
    #[test]
    fn v160_7b_a_call_listed_in_the_country_file_beats_the_prefix_rule() {
        let cty = "\
Italy: 15: 28: EU: 42.82: -12.58: -1.0: I:
    I,=IT9ROM;
Sicily: 15: 28: EU: 37.50: -14.00: -1.0: *IT9:
    IT9,=II0XYZ;
";
        let listed = listed_wae_calls(&crate::core::reference::cty::CtyData::parse(cty).unwrap());
        assert_eq!(wae_entity_with("IT9ROM", &listed), None);
        assert_eq!(wae_entity_with("II0XYZ/P", &listed), Some("IT9"));
        assert_eq!(wae_entity_with("IT9ABC", &listed), Some("IT9"));
    }

    #[test]
    fn wae_detection_prefers_cty_dat_match() {
        let dat = "Sicily:                   15:  28:  EU:   37.50:   -14.00:    -1.0:  *IT9:\n    IT9,IW9,IU9;\nScotland:                 14:  27:  EU:   56.00:     4.00:     0.0:  GM:\n    GM;\n";
        let cty = crate::core::reference::cty::CtyData::parse(dat).unwrap();
        assert_eq!(
            detect_wae_entity_with_cty("IW9ABC", Some(&cty)),
            Some("IT9")
        );
        assert_eq!(
            detect_wae_entity_with_cty("IU9XYZ", Some(&cty)),
            Some("IT9")
        );
        assert_eq!(detect_wae_entity_with_cty("GM/SP6INA", Some(&cty)), None);
    }

    #[test]
    fn wag_sonder_dok_with_leading_digits_extracts_first_ascii_letter() {
        assert_eq!(extract_wag_dok_district("50WAG"), Some('W'));
        assert_eq!(extract_wag_dok_district("75DARC"), Some('D'));
        assert_eq!(extract_wag_dok_district("B01"), Some('B'));
        assert_eq!(extract_wag_dok_district("NM"), None);
        assert_eq!(extract_wag_dok_district("1234"), None);
    }
}
