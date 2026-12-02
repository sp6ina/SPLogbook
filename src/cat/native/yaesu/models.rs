// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Profile możliwości transceiverów Yaesu dla natywnego backendu CAT.

use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile, RigVendor};
use crate::cat::rig::RigCapabilities;

pub use crate::cat::native::registry::{
    YAESU_FT450D, YAESU_FT710, YAESU_FT891, YAESU_FT991A, YAESU_FTDX10, YAESU_FTDX101D,
    YAESU_FTDX101MP, YAESU_FTDX3000,
};

fn yaesu_frequency_digits(model_id: &str) -> usize {
    let id = model_id.trim().to_ascii_uppercase();
    if id.contains("3000") || id.contains("450") {
        8
    } else {
        9
    }
}

/// Tworzy niestandardowy profil transceivera Yaesu z zadaną prędkością transmisji.
pub fn create_custom_yaesu_profile(model_id: &str, baud_rate: u32) -> RigModelProfile {
    RigModelProfile {
        model_id: "CUSTOM-YAESU",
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
            rit: true,
            xit: true,
            power: false,
            // Oficjalne instrukcje Yaesu nie definiują kalibracji SM na dBm/S-unit.
            // Backend udostępnia odczyt surowy przez raw_smeter(), nie fabrykując jednostek w RigState.
            s_meter: false,
            spots: false,
        },
        extended_capabilities: NativeRigCapabilities {
            dualwatch: model_id.contains("101") || model_id.contains("DX10"),
            main_sub_tracking: model_id.contains("101"),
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
}
