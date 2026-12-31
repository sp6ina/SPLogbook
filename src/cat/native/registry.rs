// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Rejestr profili transceiverów dla natywnych protokołów CAT.
//!
//! Zapewnia scentralizowany dostęp do zweryfikowanych parametrów modeli
//! radiowych i ich ograniczeń.

use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile, RigVendor};
use crate::cat::rig::RigCapabilities;

pub use crate::cat::native::elecraft::models::{
    ELECRAFT_K3, ELECRAFT_K3S, ELECRAFT_K4, ELECRAFT_K4D, ELECRAFT_K4HD, ELECRAFT_KX2, ELECRAFT_KX3,
};
pub use crate::cat::native::flexradio::models::{
    FLEX_6300, FLEX_6400, FLEX_6400M, FLEX_6500, FLEX_6600, FLEX_6600M, FLEX_6700, FLEX_6700R,
    FLEX_8400, FLEX_8400M, FLEX_8600, FLEX_8600M, FLEX_GENERIC,
};

// Referencyjne profile Icom CI-V (zweryfikowane z oficjalną dokumentacją Icom):

/// Icom IC-7300 — nowoczesny transceiver HF/50MHz z bezpośrednią przemianą i USB CI-V.
pub static ICOM_IC7300: RigModelProfile = RigModelProfile {
    model_id: "IC-7300",
    name: "Icom IC-7300",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0x94),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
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
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-7610 — dwuodbiornikowy flagowy transceiver HF/50MHz.
pub static ICOM_IC7610: RigModelProfile = RigModelProfile {
    model_id: "IC-7610",
    name: "Icom IC-7610",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0x98),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-705 — przenośny transceiver QRP HF/VHF/UHF ze złączem USB i Bluetooth CI-V.
pub static ICOM_IC705: RigModelProfile = RigModelProfile {
    model_id: "IC-705",
    name: "Icom IC-705",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0xA4),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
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
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-706MKIIG — klasyczny transceiver mobilny z tradycyjnym kablem CI-V (jack 3.5mm).
pub static ICOM_IC706MKIIG: RigModelProfile = RigModelProfile {
    model_id: "IC-706MKIIG",
    name: "Icom IC-706MKIIG",
    vendor: RigVendor::Icom,
    default_baud_rate: 19200,
    supported_baud_rates: &[1200, 2400, 4800, 9600, 19200],
    default_ci_v_address: Some(0x58),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: false,
        split: true,
        split_frequency: false,
        ptt: false,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: false,
        xit: false,
        power: false,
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
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter"],
};

/// Icom IC-7300MK2 — nowsza rewizja IC-7300 z własnym adresem CI-V 0xB6.
pub static ICOM_IC7300MK2: RigModelProfile = RigModelProfile {
    model_id: "IC-7300MK2",
    name: "Icom IC-7300MK2",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0xB6),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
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
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-9700 — transceiver VHF/UHF/SHF (144/430/1200 MHz) z adresacją 0xA2 i trybem DD.
pub static ICOM_IC9700: RigModelProfile = RigModelProfile {
    model_id: "IC-9700",
    name: "Icom IC-9700",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0xA2),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-7760 — dwuodbiornikowy transceiver HF/50MHz o mocy 200 W (adres 0xB2, 07 D0/D1).
pub static ICOM_IC7760: RigModelProfile = RigModelProfile {
    model_id: "IC-7760",
    name: "Icom IC-7760",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0xB2),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-905 — transceiver VHF/UHF/SHF do 10 GHz (adres 0xAC, 6-bajtowy BCD, moc max 10 W).
pub static ICOM_IC905: RigModelProfile = RigModelProfile {
    model_id: "IC-905",
    name: "Icom IC-905",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0xAC),
    frequency_bytes: 6,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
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
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Icom IC-R8600 — szerokopasmowy odbiornik komunikacyjny (adres 0x96, brak nadajnika).
pub static ICOM_ICR8600: RigModelProfile = RigModelProfile {
    model_id: "IC-R8600",
    name: "Icom IC-R8600",
    vendor: RigVendor::Icom,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: Some(0x96),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: false,
        split_frequency: false,
        ptt: false,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: false,
        power: false,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter"],
};

/// Icom IC-2730E — mobilny transceiver VHF/UHF FM o mocy 50 W (adres 0x90).
pub static ICOM_IC2730E: RigModelProfile = RigModelProfile {
    model_id: "IC-2730E",
    name: "Icom IC-2730E",
    vendor: RigVendor::Icom,
    default_baud_rate: 19200,
    supported_baud_rates: &[4800, 9600, 19200],
    default_ci_v_address: Some(0x90),
    frequency_bytes: 5,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: false,
        split: false,
        split_frequency: false,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: false,
        xit: false,
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: false,
        preamp: false,
        antenna_select: false,
        filter_width: false,
        noise_reduction: false,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

// Referencyjne profile Kenwood PC Control (zweryfikowane z oficjalną dokumentacją Kenwood):

/// Kenwood TS-590S — transceiver HF/50MHz z odbiornikiem o bezpośredniej przemianie (down-conversion) i USB Virtual COM.
pub static KENWOOD_TS590S: RigModelProfile = RigModelProfile {
    model_id: "TS-590S",
    name: "Kenwood TS-590S",
    vendor: RigVendor::Kenwood,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 11,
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
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: false,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_if", "read_smeter"],
};

/// Kenwood TS-590SG — unowocześniona wersja TS-590S z ulepszonym odbiornikiem, funkcją CW tune i Auto Information AI2.
pub static KENWOOD_TS590SG: RigModelProfile = RigModelProfile {
    model_id: "TS-590SG",
    name: "Kenwood TS-590SG",
    vendor: RigVendor::Kenwood,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 11,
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
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: false,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_if", "read_smeter"],
};

/// Kenwood TS-890S — zaawansowany transceiver HF/50MHz/70MHz z architekturą hybrid SDR, USB oraz wbudowanym interfejsem KNS LAN (Ethernet).
pub static KENWOOD_TS890S: RigModelProfile = RigModelProfile {
    model_id: "TS-890S",
    name: "Kenwood TS-890S",
    vendor: RigVendor::Kenwood,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 11,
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
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: false,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_if", "read_smeter"],
};

/// Kenwood TS-990S — flagowy dwuodbiornikowy (Main + Sub) transceiver HF/50MHz 200W z podwójnym wyświetlaczem TFT, USB i interfejsem KNS LAN.
pub static KENWOOD_TS990S: RigModelProfile = RigModelProfile {
    model_id: "TS-990S",
    name: "Kenwood TS-990S",
    vendor: RigVendor::Kenwood,
    default_baud_rate: 115_200,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 57600, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 11,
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
        power: true,
        s_meter: true,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: false,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_if", "read_smeter"],
};

// Referencyjne profile Yaesu CAT (zweryfikowane z oficjalną dokumentacją Yaesu):

/// Yaesu FT-891 — kompaktowy transceiver KF/50MHz z portem USB CAT (Enhanced COM port).
pub static YAESU_FT891: RigModelProfile = RigModelProfile {
    model_id: "FT-891",
    name: "Yaesu FT-891",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 4800,
    supported_baud_rates: &[4800, 9600, 19200, 38400],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Swap,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FT-991A — transceiver KF/50/144/430MHz z portem USB CAT (Enhanced COM port).
pub static YAESU_FT991A: RigModelProfile = RigModelProfile {
    model_id: "FT-991A",
    name: "Yaesu FT-991A",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 4800,
    supported_baud_rates: &[4800, 9600, 19200, 38400],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Swap,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FT-710 — transceiver KF/50MHz z interfejsem USB CAT (CAT-1 Enhanced COM port).
pub static YAESU_FT710: RigModelProfile = RigModelProfile {
    model_id: "FT-710",
    name: "Yaesu FT-710",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FTDX10 — transceiver KF/50/70MHz z interfejsem USB CAT (Enhanced COM port).
pub static YAESU_FTDX10: RigModelProfile = RigModelProfile {
    model_id: "FTDX10",
    name: "Yaesu FTDX10",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FTDX101D — dwuodbiornikowy transceiver HF/50MHz o mocy 100 W (9 cyfr FA).
pub static YAESU_FTDX101D: RigModelProfile = RigModelProfile {
    model_id: "FTDX101D",
    name: "Yaesu FTDX101D",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FTDX101MP — dwuodbiornikowy transceiver HF/50MHz o mocy 200 W (9 cyfr FA).
pub static YAESU_FTDX101MP: RigModelProfile = RigModelProfile {
    model_id: "FTDX101MP",
    name: "Yaesu FTDX101MP",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FTDX3000 — transceiver HF/50MHz o mocy 100 W z 8-cyfrowym formatem FA.
pub static YAESU_FTDX3000: RigModelProfile = RigModelProfile {
    model_id: "FTDX3000",
    name: "Yaesu FTDX3000",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400],
    default_ci_v_address: None,
    frequency_bytes: 8,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: true,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FT-450D — kompaktowy transceiver HF/50MHz o mocy 100 W z 8-cyfrowym formatem FA.
pub static YAESU_FT450D: RigModelProfile = RigModelProfile {
    model_id: "FT-450D",
    name: "Yaesu FT-450D",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400],
    default_ci_v_address: None,
    frequency_bytes: 8,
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
        power: true,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: false,
        main_sub_tracking: false,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: false,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Yaesu FTX-1 — przenośny transceiver SDR HF/50/144/430 MHz z 9-cyfrowym formatem FA i komendą ST.
pub static YAESU_FTX1: RigModelProfile = RigModelProfile {
    model_id: "FTX-1",
    name: "Yaesu FTX-1",
    vendor: RigVendor::Yaesu,
    default_baud_rate: 38400,
    supported_baud_rates: &[4800, 9600, 19200, 38400, 115_200],
    default_ci_v_address: None,
    frequency_bytes: 9,
    capabilities: RigCapabilities {
        frequency: true,
        mode: true,
        passband: true,
        split: true,
        split_frequency: true,
        ptt: true,
        vfo: true,
        vfo_button: crate::cat::rig::VfoButton::Select,
        rit: true,
        xit: true,
        power: false,
        s_meter: false,
        spots: false,
    },
    extended_capabilities: NativeRigCapabilities {
        dualwatch: true,
        main_sub_tracking: true,
        transceive_broadcast: true,
        attenuator: true,
        preamp: true,
        antenna_select: false,
        filter_width: true,
        noise_reduction: true,
    },
    safe_poll_commands: &["read_freq", "read_mode", "read_smeter", "read_ptt"],
};

/// Wszystkie oficjalnie zarejestrowane profile.
pub static ALL_PROFILES: &[&RigModelProfile] = &[
    &ICOM_IC7300,
    &ICOM_IC7300MK2,
    &ICOM_IC7610,
    &ICOM_IC7760,
    &ICOM_IC705,
    &ICOM_IC9700,
    &ICOM_IC905,
    &ICOM_ICR8600,
    &ICOM_IC2730E,
    &ICOM_IC706MKIIG,
    &KENWOOD_TS590S,
    &KENWOOD_TS590SG,
    &KENWOOD_TS890S,
    &KENWOOD_TS990S,
    &YAESU_FT891,
    &YAESU_FT991A,
    &YAESU_FT710,
    &YAESU_FTDX10,
    &YAESU_FTDX101D,
    &YAESU_FTDX101MP,
    &YAESU_FTDX3000,
    &YAESU_FT450D,
    &YAESU_FTX1,
    &ELECRAFT_K3,
    &ELECRAFT_K3S,
    &ELECRAFT_KX2,
    &ELECRAFT_KX3,
    &ELECRAFT_K4,
    &ELECRAFT_K4D,
    &ELECRAFT_K4HD,
    &FLEX_6300,
    &FLEX_6400,
    &FLEX_6400M,
    &FLEX_6500,
    &FLEX_6600,
    &FLEX_6600M,
    &FLEX_6700,
    &FLEX_6700R,
    &FLEX_8400,
    &FLEX_8400M,
    &FLEX_8600,
    &FLEX_8600M,
];

/// Wyszukuje profil modelu po nazwie lub identyfikatorze.
///
/// Dopasowanie jest ścisłe: najpierw cała nazwa musi być identyfikatorem lub nazwą modelu,
/// potem akceptowane są wyłącznie całe tokeny zapytania (np. `Icom IC-7610`). Dopasowanie
/// podłańcuchem jest zabronione, bo prowadziło do wyboru krótszego modelu (np. `IC-7300`
/// dla `IC-7300MK2` albo `FTDX10` dla `FTDX101D`).
pub fn find_profile_by_model(name: &str) -> Option<&'static RigModelProfile> {
    crate::core::rig_models::find_by_model(ALL_PROFILES, |p| (p.model_id, p.name), name).copied()
}

/// Wyszukuje profil modelu Icom po domyślnym adresie CI-V.
pub fn find_icom_profile_by_address(address: u8) -> Option<&'static RigModelProfile> {
    ALL_PROFILES
        .iter()
        .copied()
        .find(|p| p.vendor == RigVendor::Icom && p.default_ci_v_address == Some(address))
}

/// Zwraca listę profili dla danego producenta.
pub fn profiles_by_vendor(vendor: RigVendor) -> Vec<&'static RigModelProfile> {
    ALL_PROFILES
        .iter()
        .copied()
        .filter(|p| p.vendor == vendor)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-29: walidacja konfiguracji w `core` zna dokładnie te same modele co rejestr.
    #[test]
    fn registry_matches_core_rig_model_catalog() {
        let registry: Vec<(&str, &str)> =
            ALL_PROFILES.iter().map(|p| (p.model_id, p.name)).collect();
        assert_eq!(registry, crate::core::rig_models::KNOWN_RIG_MODELS);
    }

    #[test]
    fn test_lookup_profiles_by_name() {
        let p = find_profile_by_model("IC-7300").expect("IC-7300 profile missing");
        assert_eq!(p.default_ci_v_address, Some(0x94));
        assert_eq!(p.default_baud_rate, 115_200);
        assert!(p.supports_baud_rate(19200));
        assert!(p.supports_baud_rate(115_200));
        assert!(!p.supports_baud_rate(1200));

        let p2 = find_profile_by_model("Icom IC-7610").expect("IC-7610 missing");
        assert_eq!(p2.default_ci_v_address, Some(0x98));
        assert!(p2.extended_capabilities.dualwatch);
    }

    #[test]
    fn test_lookup_by_ci_v_address() {
        let p = find_icom_profile_by_address(0x94).expect("0x94 missing");
        assert_eq!(p.model_id, "IC-7300");

        let p2 = find_icom_profile_by_address(0xA4).expect("0xA4 missing");
        assert_eq!(p2.model_id, "IC-705");
    }

    #[test]
    fn test_profiles_by_vendor() {
        let icom_profiles = profiles_by_vendor(RigVendor::Icom);
        assert!(icom_profiles.len() >= 4);

        let kenwood_profiles = profiles_by_vendor(RigVendor::Kenwood);
        assert_eq!(kenwood_profiles.len(), 4);

        let yaesu_profiles = profiles_by_vendor(RigVendor::Yaesu);
        assert_eq!(yaesu_profiles.len(), 9);

        let elecraft_profiles = profiles_by_vendor(RigVendor::Elecraft);
        assert_eq!(elecraft_profiles.len(), 7);

        let flex_profiles = profiles_by_vendor(RigVendor::FlexRadio);
        assert_eq!(flex_profiles.len(), 12);
    }

    #[test]
    fn test_lookup_flexradio_profiles() {
        let f6400 = find_profile_by_model("FLEX-6400").expect("FLEX-6400 missing");
        assert_eq!(f6400.vendor, RigVendor::FlexRadio);
        assert_eq!(f6400.model_id, "FLEX-6400");
        assert!(f6400.capabilities.frequency);
        assert!(f6400.capabilities.ptt);

        let f6600 = find_profile_by_model("FlexRadio FLEX-6600").expect("FLEX-6600 missing");
        assert_eq!(f6600.vendor, RigVendor::FlexRadio);

        let f8400 = find_profile_by_model("FLEX-8400").expect("FLEX-8400 missing");
        assert_eq!(f8400.vendor, RigVendor::FlexRadio);

        let f8600m = find_profile_by_model("FLEX-8600M").expect("FLEX-8600M missing");
        assert_eq!(f8600m.vendor, RigVendor::FlexRadio);
    }

    #[test]
    fn test_lookup_elecraft_profiles() {
        let k3 = find_profile_by_model("K3").expect("K3 missing");
        assert_eq!(k3.vendor, RigVendor::Elecraft);
        assert_eq!(k3.default_baud_rate, 38400);
        assert!(k3.extended_capabilities.transceive_broadcast);

        let k3s = find_profile_by_model("Elecraft K3S").expect("K3S missing");
        assert_eq!(k3s.vendor, RigVendor::Elecraft);

        let kx2 = find_profile_by_model("KX2").expect("KX2 missing");
        assert_eq!(kx2.vendor, RigVendor::Elecraft);
        assert!(kx2.extended_capabilities.dualwatch);

        let kx3 = find_profile_by_model("KX3").expect("KX3 missing");
        assert_eq!(kx3.vendor, RigVendor::Elecraft);
        assert!(kx3.extended_capabilities.dualwatch);

        let k4 = find_profile_by_model("K4").expect("K4 missing");
        assert_eq!(k4.vendor, RigVendor::Elecraft);
        assert!(k4.capabilities.s_meter);

        let k4d = find_profile_by_model("K4D").expect("K4D missing");
        assert_eq!(k4d.vendor, RigVendor::Elecraft);

        let k4hd = find_profile_by_model("K4HD").expect("K4HD missing");
        assert_eq!(k4hd.vendor, RigVendor::Elecraft);
    }

    #[test]
    fn test_lookup_kenwood_profiles() {
        let ts590 = find_profile_by_model("TS-590S").expect("TS-590S missing");
        assert_eq!(ts590.vendor, RigVendor::Kenwood);
        assert_eq!(ts590.default_baud_rate, 115_200);
        assert!(ts590.extended_capabilities.transceive_broadcast);

        let ts590sg = find_profile_by_model("TS-590SG").expect("TS-590SG missing");
        assert_eq!(ts590sg.vendor, RigVendor::Kenwood);

        let ts890 = find_profile_by_model("Kenwood TS-890S").expect("TS-890S missing");
        assert_eq!(ts890.vendor, RigVendor::Kenwood);
        assert!(ts890.extended_capabilities.main_sub_tracking);

        let ts990 = find_profile_by_model("TS-990S").expect("TS-990S missing");
        assert_eq!(ts990.vendor, RigVendor::Kenwood);
        assert!(ts990.extended_capabilities.dualwatch);
    }

    #[test]
    fn test_lookup_yaesu_profiles() {
        let ft891 = find_profile_by_model("FT-891").expect("FT-891 missing");
        assert_eq!(ft891.vendor, RigVendor::Yaesu);
        assert_eq!(ft891.default_baud_rate, 4800);
        assert_eq!(ft891.frequency_bytes, 9);
        assert!(ft891.extended_capabilities.transceive_broadcast);

        let ft991a = find_profile_by_model("Yaesu FT-991A").expect("FT-991A missing");
        assert_eq!(ft991a.vendor, RigVendor::Yaesu);
        assert_eq!(ft991a.default_baud_rate, 4800);

        let ft710 = find_profile_by_model("FT-710").expect("FT-710 missing");
        assert_eq!(ft710.vendor, RigVendor::Yaesu);
        assert_eq!(ft710.default_baud_rate, 38400);

        let ftdx10 = find_profile_by_model("FTDX10").expect("FTDX10 missing");
        assert_eq!(ftdx10.vendor, RigVendor::Yaesu);
        assert_eq!(ftdx10.default_baud_rate, 38400);
        assert!(ftdx10.extended_capabilities.antenna_select);
    }

    #[test]
    fn yaesu_ft891_serial_defaults_match_manual() {
        assert_eq!(YAESU_FT891.default_baud_rate, 4800);
        assert_eq!(
            YAESU_FT891.supported_baud_rates,
            &[4800, 9600, 19200, 38400]
        );
        assert!(YAESU_FT891.supports_baud_rate(4800));
        assert!(YAESU_FT891.supports_baud_rate(9600));
        assert!(YAESU_FT891.supports_baud_rate(19200));
        assert!(YAESU_FT891.supports_baud_rate(38400));
        assert!(!YAESU_FT891.supports_baud_rate(57600));
        assert!(!YAESU_FT891.supports_baud_rate(115_200));
    }

    #[test]
    fn yaesu_ft991a_serial_defaults_match_manual() {
        assert_eq!(YAESU_FT991A.default_baud_rate, 4800);
        assert_eq!(
            YAESU_FT991A.supported_baud_rates,
            &[4800, 9600, 19200, 38400]
        );
        assert!(YAESU_FT991A.supports_baud_rate(4800));
        assert!(YAESU_FT991A.supports_baud_rate(38400));
        assert!(!YAESU_FT991A.supports_baud_rate(115_200));
    }

    #[test]
    fn yaesu_ft710_serial_defaults_match_manual() {
        assert_eq!(YAESU_FT710.default_baud_rate, 38400);
        assert_eq!(
            YAESU_FT710.supported_baud_rates,
            &[4800, 9600, 19200, 38400, 115_200]
        );
        assert!(YAESU_FT710.supports_baud_rate(4800));
        assert!(YAESU_FT710.supports_baud_rate(38400));
        assert!(YAESU_FT710.supports_baud_rate(115_200));
        assert!(!YAESU_FT710.supports_baud_rate(57600));
    }

    #[test]
    fn yaesu_ftdx10_serial_defaults_match_manual() {
        assert_eq!(YAESU_FTDX10.default_baud_rate, 38400);
        assert_eq!(
            YAESU_FTDX10.supported_baud_rates,
            &[4800, 9600, 19200, 38400, 115_200]
        );
        assert!(YAESU_FTDX10.supports_baud_rate(4800));
        assert!(YAESU_FTDX10.supports_baud_rate(38400));
        assert!(YAESU_FTDX10.supports_baud_rate(115_200));
        assert!(!YAESU_FTDX10.supports_baud_rate(57600));
    }

    #[test]
    fn yaesu_ft891_frequency_digits_match_manual() {
        assert_eq!(YAESU_FT891.frequency_digits(), 9);
        assert_eq!(YAESU_FT891.frequency_bytes, 9);
    }

    #[test]
    fn yaesu_ft991a_frequency_digits_match_manual() {
        assert_eq!(YAESU_FT991A.frequency_digits(), 9);
        assert_eq!(YAESU_FT991A.frequency_bytes, 9);
    }

    #[test]
    fn yaesu_ft710_frequency_digits_match_manual() {
        assert_eq!(YAESU_FT710.frequency_digits(), 9);
        assert_eq!(YAESU_FT710.frequency_bytes, 9);
    }

    #[test]
    fn yaesu_ftdx10_frequency_digits_match_manual() {
        assert_eq!(YAESU_FTDX10.frequency_digits(), 9);
        assert_eq!(YAESU_FTDX10.frequency_bytes, 9);
    }

    #[test]
    fn yaesu_legacy_binary_not_advertised_without_codec() {
        assert!(find_profile_by_model("FT-817").is_none());
        assert!(find_profile_by_model("FT-817ND").is_none());
        assert!(find_profile_by_model("FT-818").is_none());
        assert!(find_profile_by_model("FT-857").is_none());
        assert!(find_profile_by_model("FT-857D").is_none());
        assert!(find_profile_by_model("FT-897").is_none());
        assert!(find_profile_by_model("FT-897D").is_none());
        assert!(find_profile_by_model("FT-100").is_none());
    }

    #[test]
    fn flex_6700r_is_a_receiver_without_transmit() {
        let receiver = find_profile_by_model("FLEX-6700R").expect("FLEX-6700R profile");
        assert_eq!(receiver.model_id, "FLEX-6700R");
        assert!(!receiver.capabilities.ptt);
        assert!(!receiver.capabilities.power);

        let transceiver = find_profile_by_model("FLEX-6700").expect("FLEX-6700 profile");
        assert!(transceiver.capabilities.ptt);
        assert!(transceiver.capabilities.power);
    }

    #[test]
    fn model_lookup_never_shadows_longer_names() {
        // Brak profilu musi oznaczać brak dopasowania, nie krótszy model.
        assert_eq!(
            find_profile_by_model("IC-7300MK2").map(|p| p.model_id),
            Some("IC-7300MK2"),
            "IC-7300MK2 must resolve to its own profile, not IC-7300"
        );
        assert_eq!(
            find_profile_by_model("FTDX101D").map(|p| p.model_id),
            Some("FTDX101D"),
            "FTDX101D must resolve to its own profile, not FTDX10"
        );
        assert_eq!(
            find_profile_by_model("FLEX-6700R")
                .expect("FLEX-6700R")
                .model_id,
            "FLEX-6700R",
            "FLEX-6700R must resolve to itself, not to FLEX-6700"
        );

        assert_eq!(find_profile_by_model("K3S").expect("K3S").model_id, "K3S");
        assert_eq!(find_profile_by_model("K4D").expect("K4D").model_id, "K4D");
        assert_eq!(
            find_profile_by_model("Icom IC-7610")
                .expect("IC-7610")
                .model_id,
            "IC-7610"
        );
    }
}
