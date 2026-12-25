// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nazwy emisji FLDigi (`modem.get_name` i pole `MODE` jego rekordu ADIF) zamienione na parę
//! `MODE` + `SUBMODE` z ADIF 3.1.8. Źródła opisuje `docs/DIGITAL_MODES_CONTRACT.md`.

use crate::core::qso::{QsoRecord, normalize_mode_and_submode, station_mode};

/// Emisja i odmiana według ADIF.
pub type AdifMode = (String, Option<String>);

/// Odmiany z ADIF 3.1.8, których używa FLDigi. Innej odmiany (`PSK125R`, `THOR32`, każda
/// `CONTESTI`) nie wpisujemy do `SUBMODE`, bo inne programy jej nie znają.
const PSK: &[&str] = &[
    "8PSK125",
    "8PSK125F",
    "8PSK125FL",
    "8PSK250",
    "8PSK250F",
    "8PSK250FL",
    "8PSK500",
    "8PSK500F",
    "8PSK1000",
    "8PSK1000F",
    "8PSK1200F",
    "PSK31",
    "PSK63",
    "PSK63F",
    "PSK63RC4",
    "PSK63RC5",
    "PSK63RC10",
    "PSK63RC20",
    "PSK63RC32",
    "PSK125",
    "PSK125RC4",
    "PSK125RC5",
    "PSK125RC10",
    "PSK125RC12",
    "PSK125RC16",
    "PSK250",
    "PSK250RC2",
    "PSK250RC3",
    "PSK250RC5",
    "PSK250RC6",
    "PSK250RC7",
    "PSK500",
    "PSK500RC2",
    "PSK500RC3",
    "PSK500RC4",
    "PSK800RC2",
    "PSK1000",
    "PSK1000RC2",
    "QPSK31",
    "QPSK63",
    "QPSK125",
    "QPSK250",
    "QPSK500",
];
const MFSK: &[&str] = &[
    "MFSK4", "MFSK8", "MFSK11", "MFSK16", "MFSK22", "MFSK31", "MFSK32", "MFSK64", "MFSK64L",
    "MFSK128", "MFSK128L",
];
const THOR: &[&str] = &[
    "THOR4", "THOR5", "THOR8", "THOR11", "THOR16", "THOR22", "THOR25X4", "THOR50X1", "THOR50X2",
    "THOR100",
];
const OLIVIA: &[&str] = &[
    "OLIVIA 4/125",
    "OLIVIA 4/250",
    "OLIVIA 8/250",
    "OLIVIA 8/500",
    "OLIVIA 16/500",
    "OLIVIA 16/1000",
    "OLIVIA 32/1000",
];
const HELL: &[&str] = &[
    "SLOWHELL", "HELLX5", "HELLX9", "FSKH245", "FSKH105", "HELL80",
];

/// Emisja ADIF dla nazwy z FLDigi; `None`, gdy to nie jest emisja łączności (`NULL`, analiza
/// widma, WWV) albo nazwa jest pusta. Nieznana nazwa zostaje bez zmian: nowszy FLDigi może znać
/// emisje, których ta tabela nie zna.
#[must_use]
pub fn adif_mode(name: &str) -> Option<AdifMode> {
    let name = name.trim().to_ascii_uppercase();
    let of = |mode: &str, submode: &str| Some((mode.to_string(), Some(submode.to_string())));
    let plain = |mode: &str| Some((mode.to_string(), None));
    let known = |list: &[&str], mode: &str, submode: &str| {
        let submode = list.iter().find(|known| **known == submode);
        Some((mode.to_string(), submode.map(|known| (*known).to_string())))
    };
    match name.as_str() {
        "" | "NULL" | "WWV" | "ANALYSIS" | "FMT" | "RSID_EOT" | "EOT" => return None,
        "NAVTEX" | "SITORB" => return of("TOR", &name),
        "FELDHELL" | "HELL" => return plain("HELL"),
        "DOMEXM" | "DOMINO" => return plain("DOMINO"),
        "WEFAX576" | "WEFAX288" | "FAX" => return plain("FAX"),
        "SCAMPFSK" => return of("FSK", "SCAMP_FAST"),
        "SCFSKSLW" => return of("FSK", "SCAMP_SLOW"),
        "SCFSKVSL" => return of("FSK", "SCAMP_VSLOW"),
        "SCFSKFST" => return plain("FSK"),
        "SCAMPOOK" => return of("MTONE", "SCAMP_OO"),
        "SCOOKSLW" => return of("MTONE", "SCAMP_OO_SLW"),
        "THROB1" | "THROB2" | "THROB4" => return of("THRB", &name),
        _ => {}
    }
    if let Some(rate) = name.strip_prefix("DOMEX").or(name.strip_prefix("DOMX")) {
        return of("DOMINO", &format!("DOM{rate}"));
    }
    if let Some(rate) = name.strip_prefix("THRBX") {
        return of("THRB", &format!("THRBX{rate}"));
    }
    if let Some(variant) = name.strip_prefix("OLIVIA") {
        let variant = variant.trim_start_matches(['-', ' ']);
        return match tones_and_width(variant) {
            Some(variant) => known(OLIVIA, "OLIVIA", &format!("OLIVIA {variant}")),
            None => plain("OLIVIA"),
        };
    }
    for (prefix, mode) in [("CONT", "CONTESTI"), ("MT63", "MT63"), ("OFDM", "OFDM")] {
        if name.starts_with(prefix) {
            return plain(mode);
        }
    }
    if HELL.contains(&name.as_str()) {
        return of("HELL", &name);
    }
    if name.starts_with("THOR") {
        return known(THOR, "THOR", &name.replacen("THOR-", "THOR", 1));
    }
    if name.starts_with("MFSK") {
        return known(MFSK, "MFSK", &name);
    }
    if name.contains("PSK") {
        let bare = name.strip_prefix('B').unwrap_or(&name);
        return known(PSK, "PSK", bare);
    }
    Some((name, None))
}

/// Emisja do pola formularza: jedna nazwa, z której zapis QSO odtworzy `MODE`, a jeśli umie, to
/// także `SUBMODE`. Pełną odmianę ma QSO zapisane w FLDigi.
#[must_use]
pub fn form_mode(name: &str) -> Option<String> {
    let (mode, submode) = adif_mode(name)?;
    let whole = submode.clone().filter(|submode| {
        normalize_mode_and_submode(submode, None) == (mode.clone(), Some(submode.clone()))
    });
    // Odmiany, z której zapis nie odtworzyłby emisji (`8PSK1000F`), w formularzu nie ma.
    let form = whole.unwrap_or_else(|| station_mode(&mode, submode.as_deref()));
    let kept = normalize_mode_and_submode(&form, None).0 == mode;
    Some(if kept { form } else { mode })
}

/// `16/1K` albo `16/1000` jako `16/1000`; `None`, gdy tekst nie jest parą liczb.
fn tones_and_width(text: &str) -> Option<String> {
    let (tones, width) = text.split_once('/')?;
    let width = match width.strip_suffix('K') {
        Some(thousands) => thousands.parse::<u32>().ok()?.checked_mul(1000)?,
        None => width.parse().ok()?,
    };
    let tones: u32 = tones.parse().ok()?;
    Some(format!("{tones}/{width}"))
}

/// Emisja rekordu ADIF od FLDigi według [`adif_mode`]. Pełniejsza nazwa stoi w `SUBMODE`, ale
/// FLDigi nie zawsze ją wpisuje.
pub fn fix_mode(qso: &mut QsoRecord) {
    let submode = (qso.submode.as_deref())
        .map(str::trim)
        .filter(|submode| !submode.is_empty());
    // `USB` / `LSB` w SUBMODE opisuje wstęgę, a nie emisję FLDigi.
    if qso.mode.eq_ignore_ascii_case("SSB") {
        return;
    }
    if let Some((mode, submode)) = adif_mode(submode.unwrap_or(&qso.mode)) {
        (qso.mode, qso.submode) = (mode, submode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::adif::AdifEngine;

    fn mode(name: &str) -> (String, String) {
        let (mode, submode) = adif_mode(name).unwrap_or_default();
        (mode, submode.unwrap_or_default())
    }

    /// Nazwy z tabeli `mode_info` FLDigi 4.2.13 (`src/globals/globals.cxx`).
    #[test]
    fn v160_4a_fldigi_mode_names_become_adif_modes() {
        for (name, adif, submode) in [
            ("CW", "CW", ""),
            ("RTTY", "RTTY", ""),
            ("BPSK31", "PSK", "PSK31"),
            ("BPSK63F", "PSK", "PSK63F"),
            ("QPSK125", "PSK", "QPSK125"),
            ("8PSK1000F", "PSK", "8PSK1000F"),
            ("PSK250RC6", "PSK", "PSK250RC6"),
            ("PSK125R", "PSK", ""),
            ("MFSK16", "MFSK", "MFSK16"),
            ("MFSK128L", "MFSK", "MFSK128L"),
            ("OLIVIA", "OLIVIA", ""),
            ("OLIVIA-4/125", "OLIVIA", "OLIVIA 4/125"),
            ("OLIVIA-16/1K", "OLIVIA", "OLIVIA 16/1000"),
            ("DOMEXM", "DOMINO", ""),
            ("DOMEX4", "DOMINO", "DOM4"),
            ("DOMX22", "DOMINO", "DOM22"),
            ("OLIVIA-64/2K", "OLIVIA", ""),
            ("Cont-8/250", "CONTESTI", ""),
            ("THOR25x4", "THOR", "THOR25X4"),
            ("THOR32", "THOR", ""),
            ("THROB2", "THRB", "THROB2"),
            ("THRBX4", "THRB", "THRBX4"),
            ("FELDHELL", "HELL", ""),
            ("HELL80", "HELL", "HELL80"),
            ("MT63-1KL", "MT63", ""),
            ("NAVTEX", "TOR", "NAVTEX"),
            ("SCAMPFSK", "FSK", "SCAMP_FAST"),
            ("FSQ", "FSQ", ""),
            ("WWV", "", ""),
            ("ANALYSIS", "", ""),
            ("NULL", "", ""),
        ] {
            assert_eq!(mode(name), (adif.into(), submode.into()), "{name}");
        }
    }

    #[test]
    fn v160_4a_a_fldigi_mode_survives_the_common_name_and_the_export() {
        for name in [
            "BPSK31",
            "MFSK16",
            "OLIVIA-4/125",
            "DOMEX4",
            "RTTY",
            "THOR16",
        ] {
            let (mode, submode) = adif_mode(name).unwrap();
            let mut qso = QsoRecord::new("K1ABC", "20m", mode.clone());
            qso.submode.clone_from(&submode);
            qso.qso_date = "20260102".into();
            qso.time_on = "1015".into();
            let adif = crate::core::adif::export_adif(&[qso], "", "");
            let back = AdifEngine::parse_reader(std::io::Cursor::new(adif.as_bytes()));
            assert_eq!(
                (&back[0].mode, &back[0].submode),
                (&mode, &submode),
                "{name}"
            );
            // Import tego samego QSO z pliku FLDigi daje tę samą emisję stacji.
            let common = station_mode(&mode, submode.as_deref());
            assert_eq!(
                common,
                station_mode(&back[0].mode, back[0].submode.as_deref())
            );
        }
    }

    #[test]
    fn v160_4a_the_form_gets_one_mode_name() {
        for (name, form) in [
            ("BPSK31", Some("PSK31")),
            // Pole formularza nie ma odmiany, której zapis ręczny nie umie odtworzyć.
            ("QPSK63", Some("PSK")),
            ("MFSK16", Some("MFSK")),
            ("RTTY", Some("RTTY")),
            ("MT63-1KL", Some("MT63")),
            ("ANALYSIS", None),
        ] {
            assert_eq!(form_mode(name).as_deref(), form, "{name}");
        }
        // Żadna nazwa z formularza nie zmienia emisji QSO.
        for name in ["OLIVIA-4/125", "DOMEX4", "THOR16", "THROB2", "8PSK1000F"] {
            let form = form_mode(name).unwrap();
            let (mode, submode) = normalize_mode_and_submode(&form, None);
            let (expected, detail) = adif_mode(name).unwrap();
            assert_eq!(mode, expected, "{name}");
            assert!(submode.is_none() || submode == detail, "{name}");
        }
    }

    #[test]
    fn v160_4a_a_fldigi_record_gets_the_full_mode() {
        for (adif, adif_sub, mode, submode) in [
            ("PSK", Some("PSK31"), "PSK", Some("PSK31")),
            (
                "OLIVIA",
                Some("OLIVIA 16/1K"),
                "OLIVIA",
                Some("OLIVIA 16/1000"),
            ),
            ("DOMINO", None, "DOMINO", None),
            ("SSB", Some("USB"), "SSB", Some("USB")),
            ("CW", None, "CW", None),
        ] {
            let mut qso = QsoRecord::new("K1ABC", "20m", adif);
            qso.submode = adif_sub.map(str::to_string);
            fix_mode(&mut qso);
            assert_eq!((qso.mode.as_str(), qso.submode.as_deref()), (mode, submode));
        }
    }
}
