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
            split: true,
            split_frequency: true,
            ptt: true,
            vfo: true,
            rit: true,
            xit: true,
            power: true,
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
