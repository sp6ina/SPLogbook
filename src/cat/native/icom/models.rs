// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Profile referencyjnych modeli Icom.

use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile, RigVendor};
use crate::cat::rig::RigCapabilities;

pub use crate::cat::native::registry::{
    ICOM_IC705, ICOM_IC706MKIIG, ICOM_IC905, ICOM_IC2730E, ICOM_IC7300, ICOM_IC7300MK2,
    ICOM_IC7610, ICOM_IC7760, ICOM_IC9700, ICOM_ICR8600,
};

fn canonical_custom_icom_model_id(model: &str) -> &'static str {
    let clean = model.trim().to_ascii_uppercase();
    let clean = clean.strip_prefix("ICOM ").unwrap_or(&clean).trim();
    match clean {
        "IC-7300MK2" | "IC7300MK2" => "IC-7300MK2",
        "IC-7760" | "IC7760" => "IC-7760",
        "IC-9700" | "IC9700" => "IC-9700",
        "IC-905" | "IC905" => "IC-905",
        "IC-R8600" | "ICR8600" => "IC-R8600",
        "IC-2730E" | "IC-2730" | "IC2730E" | "IC2730" => "IC-2730E",
        "IC-7100" | "IC7100" => "IC-7100",
        "IC-718" | "IC718" => "IC-718",
        "IC-7000" | "IC7000" => "IC-7000",
        _ => "CUSTOM-ICOM",
    }
}

/// Tworzy profil Icom z domyślnymi parametrami na podstawie nazwy modelu i adresu.
pub fn create_custom_icom_profile(model: &str, address: u8, baud_rate: u32) -> RigModelProfile {
    let model_id = canonical_custom_icom_model_id(model);
    let frequency_bytes = if model_id == "IC-905" { 6 } else { 5 };
    // IC-R8600 jest odbiornikiem: bez nadajnika, regulacji mocy, split i XIT.
    let has_tx = model_id != "IC-R8600";
    RigModelProfile {
        model_id,
        name: if model_id == "CUSTOM-ICOM" {
            "Custom Icom Transceiver"
        } else {
            model_id
        },
        vendor: RigVendor::Icom,
        default_baud_rate: baud_rate,
        supported_baud_rates: &[1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200],
        default_ci_v_address: Some(address),
        frequency_bytes,
        capabilities: RigCapabilities {
            frequency: true,
            mode: true,
            passband: true,
            split: has_tx,
            split_frequency: has_tx,
            ptt: has_tx,
            vfo: true,
            vfo_button: crate::cat::rig::VfoButton::Select,
            rit: true,
            xit: has_tx,
            power: has_tx,
            s_meter: true,
            spots: false,
        },
        extended_capabilities: NativeRigCapabilities {
            dualwatch: false,
            main_sub_tracking: false,
            transceive_broadcast: true,
            attenuator: false,
            preamp: false,
            antenna_select: false,
            filter_width: false,
            noise_reduction: false,
        },
        safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_ic_r8600_profile_is_receive_only() {
        for name in ["IC-R8600", "ICR8600", "ic-r8600"] {
            let profile = create_custom_icom_profile(name, 0x96, 115_200);
            assert_eq!(profile.model_id, "IC-R8600", "{name}");
            assert!(!profile.capabilities.ptt, "{name}");
            assert!(!profile.capabilities.power, "{name}");
            assert!(!profile.capabilities.split, "{name}");
            assert_eq!(profile.max_power_watts(), 0.0, "{name}");
        }
        let transceiver = create_custom_icom_profile("IC-7300", 0x94, 115_200);
        assert!(transceiver.capabilities.ptt);
        assert!(transceiver.capabilities.power);
    }

    #[test]
    fn ic9700_power_scale_follows_the_band() {
        assert_eq!(ICOM_IC9700.max_power_watts_at(144_300_000), 100.0);
        assert_eq!(ICOM_IC9700.max_power_watts_at(432_200_000), 75.0);
        assert_eq!(ICOM_IC9700.max_power_watts_at(1_296_200_000), 10.0);
        // Inne modele: stała pełna skala.
        assert_eq!(ICOM_IC7300.max_power_watts_at(432_200_000), 100.0);
        assert_eq!(ICOM_ICR8600.max_power_watts_at(432_200_000), 0.0);
    }
}
