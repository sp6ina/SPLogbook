// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Profile możliwości transceiverów Yaesu dla natywnego backendu CAT.

use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile, RigVendor};
use crate::cat::rig::RigCapabilities;

pub use crate::cat::native::registry::{
    YAESU_FT450D, YAESU_FT710, YAESU_FT891, YAESU_FT991A, YAESU_FTDX10, YAESU_FTDX101D,
    YAESU_FTDX101MP, YAESU_FTDX3000,
};

/// Modele Yaesu z 8-cyfrowym polem częstotliwości (`FA`/`FB`/`IF`), w postaci
/// znormalizowanej przez [`normalized_yaesu_model`]. Warianty (np. FT-450D,
/// FTDX5000MP) są dopasowywane po prefiksie.
const EIGHT_DIGIT_MODELS: &[&str] = &[
    "FT450", "FT950", "FT2000", "FTDX1200", "FTDX3000", "FTDX5000",
];

/// Identyfikator modelu bez wpływu wielkości liter i separatorów (`ft-450d` → `FT450D`).
pub fn normalized_yaesu_model(model_id: &str) -> String {
    model_id
        .trim()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Czy model używa 8-cyfrowego pola częstotliwości.
pub fn uses_eight_digit_frequency(model_id: &str) -> bool {
    let id = normalized_yaesu_model(model_id);
    EIGHT_DIGIT_MODELS.iter().any(|model| id.starts_with(model))
}

fn yaesu_frequency_digits(model_id: &str) -> usize {
    if uses_eight_digit_frequency(model_id) {
        8
    } else {
        9
    }
}

/// Profil modelu spoza listy.
pub const CUSTOM_YAESU_PROFILE: &str = "CUSTOM-YAESU";

/// Tworzy niestandardowy profil transceivera Yaesu z zadaną prędkością transmisji.
pub fn create_custom_yaesu_profile(model_id: &str, baud_rate: u32) -> RigModelProfile {
    let id = normalized_yaesu_model(model_id);
    RigModelProfile {
        model_id: CUSTOM_YAESU_PROFILE,
        name: "Custom Yaesu Compatible Transceiver",
        vendor: RigVendor::Yaesu,
        default_baud_rate: baud_rate,
        supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
        default_ci_v_address: None,
        frequency_bytes: yaesu_frequency_digits(model_id),
        capabilities: RigCapabilities {
            frequency: true,
            mode: true,
            passband: false,
            split: true,
            split_frequency: true,
            ptt: true,
            vfo: true,
            vfo_button: crate::cat::rig::VfoButton::Select,
            rit: true,
            xit: true,
            power: false,
            // Oficjalne instrukcje Yaesu nie definiują kalibracji SM na dBm/S-unit.
            // Backend udostępnia odczyt surowy przez raw_smeter(), nie fabrykując jednostek w RigState.
            s_meter: false,
            spots: false,
        },
        extended_capabilities: NativeRigCapabilities {
            dualwatch: id.contains("101") || id.contains("DX10"),
            main_sub_tracking: id.contains("101"),
            transceive_broadcast: true,
            attenuator: true,
            preamp: true,
            antenna_select: true,
            filter_width: true,
            noise_reduction: true,
        },
        safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaesu_profile_smeter_semantics_are_explicit() {
        use crate::cat::native::registry::{YAESU_FT710, YAESU_FT891, YAESU_FT991A, YAESU_FTDX10};
        assert!(!YAESU_FT891.capabilities.s_meter);
        assert!(!YAESU_FT991A.capabilities.s_meter);
        assert!(!YAESU_FT710.capabilities.s_meter);
        assert!(!YAESU_FTDX10.capabilities.s_meter);

        let custom = create_custom_yaesu_profile("FT-891", 38400);
        assert!(!custom.capabilities.s_meter);
    }

    #[test]
    fn test_custom_yaesu_profile() {
        let profile = create_custom_yaesu_profile("FT-891", 115_200);
        assert_eq!(profile.vendor, RigVendor::Yaesu);
        assert_eq!(profile.default_baud_rate, 115_200);
        assert_eq!(profile.frequency_bytes, 9);
        assert!(profile.supports_baud_rate(115_200));
        assert!(profile.extended_capabilities.transceive_broadcast);

        assert_eq!(
            create_custom_yaesu_profile("FTDX3000", 38400).frequency_bytes,
            8
        );
        assert_eq!(
            create_custom_yaesu_profile("FT-450D", 38400).frequency_bytes,
            8
        );
    }

    #[test]
    fn eight_digit_models_are_matched_case_and_separator_insensitively() {
        for model in [
            "FT-450",
            "ft-450d",
            "FT950",
            "ft-950",
            "FT-2000",
            "FT2000D",
            "FTDX1200",
            "ftdx-1200",
            "FTDX3000",
            "ftdx3000",
            "FTDX5000",
            "FTDX5000MP",
        ] {
            assert!(uses_eight_digit_frequency(model), "{model}");
            assert_eq!(create_custom_yaesu_profile(model, 38400).frequency_bytes, 8);
        }
        for model in [
            "FT-891",
            "ft-891",
            "FT-991A",
            "FT-710",
            "FTDX10",
            "ftdx101d",
            "FTDX101MP",
            "FTX-1",
        ] {
            assert!(!uses_eight_digit_frequency(model), "{model}");
            assert_eq!(create_custom_yaesu_profile(model, 38400).frequency_bytes, 9);
        }
    }

    #[test]
    fn custom_profile_heuristics_ignore_letter_case() {
        let lower = create_custom_yaesu_profile("ftdx101mp", 38400);
        let upper = create_custom_yaesu_profile("FTDX101MP", 38400);
        assert!(lower.extended_capabilities.dualwatch);
        assert!(lower.extended_capabilities.main_sub_tracking);
        assert_eq!(
            lower.extended_capabilities.dualwatch,
            upper.extended_capabilities.dualwatch
        );
        assert!(
            create_custom_yaesu_profile("ftdx10", 38400)
                .extended_capabilities
                .dualwatch
        );
    }
}
