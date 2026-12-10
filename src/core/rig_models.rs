// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Wiedza o modelach radiostacji potrzebna walidacji konfiguracji CAT w warstwie `core`
//! (D-29, `v1.5.0` #2): katalog identyfikatorów i nazw modeli, algorytm dopasowania nazwy
//! modelu oraz udokumentowane adresy CI-V Icom.
//!
//! Rejestr profili (`cat::native::registry`) i kodek CI-V korzystają z tych samych funkcji,
//! więc walidacja konfiguracji i fabryka połączeń zawsze rozpoznają te same modele.
//! [`KNOWN_RIG_MODELS`] musi odpowiadać `ALL_PROFILES` element po elemencie — pilnuje tego
//! test `registry_matches_core_rig_model_catalog` w `cat::native::registry`.

/// `(model_id, name)` każdego profilu z rejestru, w kolejności `ALL_PROFILES`.
pub const KNOWN_RIG_MODELS: &[(&str, &str)] = &[
    ("IC-7300", "Icom IC-7300"),
    ("IC-7300MK2", "Icom IC-7300MK2"),
    ("IC-7610", "Icom IC-7610"),
    ("IC-7760", "Icom IC-7760"),
    ("IC-705", "Icom IC-705"),
    ("IC-9700", "Icom IC-9700"),
    ("IC-905", "Icom IC-905"),
    ("IC-R8600", "Icom IC-R8600"),
    ("IC-2730E", "Icom IC-2730E"),
    ("IC-706MKIIG", "Icom IC-706MKIIG"),
    ("TS-590S", "Kenwood TS-590S"),
    ("TS-590SG", "Kenwood TS-590SG"),
    ("TS-890S", "Kenwood TS-890S"),
    ("TS-990S", "Kenwood TS-990S"),
    ("FT-891", "Yaesu FT-891"),
    ("FT-991A", "Yaesu FT-991A"),
    ("FT-710", "Yaesu FT-710"),
    ("FTDX10", "Yaesu FTDX10"),
    ("FTDX101D", "Yaesu FTDX101D"),
    ("FTDX101MP", "Yaesu FTDX101MP"),
    ("FTDX3000", "Yaesu FTDX3000"),
    ("FT-450D", "Yaesu FT-450D"),
    ("FTX-1", "Yaesu FTX-1"),
    ("K3", "Elecraft K3"),
    ("K3S", "Elecraft K3S"),
    ("KX2", "Elecraft KX2"),
    ("KX3", "Elecraft KX3"),
    ("K4", "Elecraft K4"),
    ("K4D", "Elecraft K4D"),
    ("K4HD", "Elecraft K4HD"),
    ("FLEX-6300", "FlexRadio FLEX-6300"),
    ("FLEX-6400", "FlexRadio FLEX-6400"),
    ("FLEX-6400M", "FlexRadio FLEX-6400M"),
    ("FLEX-6500", "FlexRadio FLEX-6500"),
    ("FLEX-6600", "FlexRadio FLEX-6600"),
    ("FLEX-6600M", "FlexRadio FLEX-6600M"),
    ("FLEX-6700", "FlexRadio FLEX-6700"),
    ("FLEX-6700R", "FlexRadio FLEX-6700R"),
    ("FLEX-8400", "FlexRadio FLEX-8400"),
    ("FLEX-8400M", "FlexRadio FLEX-8400M"),
    ("FLEX-8600", "FlexRadio FLEX-8600"),
    ("FLEX-8600M", "FlexRadio FLEX-8600M"),
];

/// Dopasowanie nazwy modelu do elementu katalogu.
///
/// Dopasowanie jest ścisłe: najpierw cała nazwa musi być identyfikatorem lub nazwą modelu,
/// potem akceptowane są wyłącznie całe tokeny zapytania (np. `Icom IC-7610`). Dopasowanie
/// podłańcuchem jest zabronione, bo prowadziło do wyboru krótszego modelu (np. `IC-7300`
/// dla `IC-7300MK2` albo `FTDX10` dla `FTDX101D`).
pub fn find_by_model<'a, T>(
    items: &'a [T],
    ident: impl Fn(&T) -> (&str, &str),
    name: &str,
) -> Option<&'a T> {
    let query = name.trim().to_ascii_uppercase();
    if query.is_empty() {
        return None;
    }
    if let Some(item) = items.iter().find(|item| {
        let (model_id, model_name) = ident(item);
        model_id.eq_ignore_ascii_case(&query) || model_name.eq_ignore_ascii_case(&query)
    }) {
        return Some(item);
    }
    let tokens: Vec<&str> = query.split_whitespace().collect();
    items
        .iter()
        .filter(|item| {
            let model_id = ident(item).0.to_ascii_uppercase();
            tokens.iter().any(|token| *token == model_id)
        })
        .max_by_key(|item| ident(item).0.len())
}

/// Czy nazwa modelu odpowiada profilowi z rejestru.
#[must_use]
pub fn is_known_rig_model(name: &str) -> bool {
    find_by_model(KNOWN_RIG_MODELS, |&(id, name)| (id, name), name).is_some()
}

/// Zwraca udokumentowany adres CI-V modelu Icom, o ile jest znany.
///
/// Brak wpisu oznacza brak wiedzy, a nie adres `0x44` (IC-738): wywołujący musi
/// wtedy użyć adresu skonfigurowanego przez operatora albo zgłosić błąd.
#[must_use]
pub fn icom_default_civ_address(model: &str) -> Option<u8> {
    let model_upper = model.trim().to_ascii_uppercase();
    if let Some(addr) = icom_civ_lookup(&model_upper) {
        return Some(addr);
    }
    let base: &str = model_upper
        .strip_suffix("MKIIG")
        .or_else(|| model_upper.strip_suffix("MKII"))
        .or_else(|| model_upper.strip_suffix("MKIII"))
        .unwrap_or(&model_upper);

    icom_civ_lookup(base)
}

fn icom_civ_lookup(model: &str) -> Option<u8> {
    let addr = match model {
        "IC-275" => 0x10,
        "IC-375" => 0x12,
        "IC-475" => 0x14,
        "IC-575" => 0x16,
        "IC-725" => 0x28,
        "IC-726" => 0x2A,
        "IC-728" | "IC-765" => 0x2C,
        "IC-729" => 0x2E,
        "IC-735" => 0x04,
        "IC-736" => 0x40,
        "IC-737" => 0x3C,
        "IC-738" => 0x44,
        "IC-746" => 0x56,
        "IC-746PRO" => 0x66,
        "IC-751" => 0x1C,
        "IC-756" => 0x50,
        "IC-756PRO" => 0x5C,
        "IC-756PROII" => 0x64,
        "IC-756PROIII" => 0x6E,
        "IC-761" => 0x1E,
        "IC-775" => 0x46,
        "IC-781" => 0x26,
        "IC-78" => 0x62,
        "IC-7000" => 0x70,
        "IC-703" => 0x68,
        "IC-706" => 0x48,
        "IC-706MKII" => 0x4E,
        "IC-706MKIIG" => 0x58,
        "IC-707" => 0x3E,
        "IC-7100" => 0x88,
        "IC-718" => 0x5E,
        "IC-7200" => 0x76,
        "IC-7300" => 0x94,
        "IC-7300MK2" => 0xB6,
        "IC-7760" => 0xB2,
        "IC-7410" => 0x80,
        "IC-7600" => 0x7A,
        "IC-7610" => 0x98,
        "IC-7700" => 0x74,
        "IC-7800" => 0x6A,
        "IC-7850" | "IC-7851" | "IC-7850/7851" => 0x8E,
        "IC-910" => 0x60,
        "IC-9100" => 0x7C,
        "IC-970" => 0x27,
        "IC-9700" => 0xA2,
        "IC-705" => 0xA4,
        "IC-905" => 0xAC,
        "IC-R8600" => 0x96,
        "IC-2730E" => 0x90,
        "IC-821H" => 0x4C,
        "IC-820H" => 0x4A,
        "IC-1271" => 0x24,
        "IC-1275" => 0x18,
        "IC-271" => 0x20,
        "IC-471" => 0x22,
        _ => return None,
    };
    Some(addr)
}
