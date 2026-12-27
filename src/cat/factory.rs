// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Fabryka backendów radiowych ([`RigBackendFactory`]) (NATIVE-6B).
//!
//! Tworzy instancje [`RigBackend`] dla wszystkich 8 wspieranych backendów
//! na podstawie zwalidowanego modelu [`RigConfig`].
//!
//! # Gwarancje architektoniczne:
//! - Dokładnie jeden wariant konfiguracji na backend.
//! - Brak stringowego dispatchu w logice tworzenia.
//! - Całkowity zakaz fallbacku na Hamlib lub inny pierwszy backend.
//! - Tworzenie backendu nie wykonuje I/O, nie nawiązuje połączenia i nie keyuje nadajnika.
//! - Bezpieczny `Debug` nieujawniający danych poufnych.

use std::fmt;

use crate::cat::backend::RigBackend;
use crate::cat::config::{
    CatConfigValidationError, ElecraftTransportConfig, FlexRadioConnectionConfig,
    KenwoodTransportConfig, RigBackendConfig, RigConfig,
};
use crate::cat::flrig::FlrigBackend;
use crate::cat::hamlib::HamlibBackend;
use crate::cat::native::elecraft::models::{ELECRAFT_K3_PROFILE, find_elecraft_profile};
use crate::cat::native::elecraft::{ElecraftBackend, ElecraftConnection, ElecraftTcpConfig};
use crate::cat::native::flexradio::FlexRadioBackend;
use crate::cat::native::flexradio::client::FlexRadioConfig;
use crate::cat::native::flexradio::slice::FlexSliceId;
use crate::cat::native::icom::IcomCiVBackend;
use crate::cat::native::icom::codec::CiV;
use crate::cat::native::icom::models::create_custom_icom_profile;
use crate::cat::native::kenwood::KenwoodBackend;
use crate::cat::native::kenwood::lan::KenwoodLanConfig;
use crate::cat::native::kenwood::models::create_custom_kenwood_profile;
use crate::cat::native::registry::find_profile_by_model;
use crate::cat::native::transport::SerialConfig;
use crate::cat::native::yaesu::YaesuBackend;
use crate::cat::native::yaesu::models::create_custom_yaesu_profile;
use crate::cat::tci::TciBackend;
use crate::core::cat_config::KnsLogin;

/// Typowane błędy tworzenia backendu radiowego w fabryce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactoryError {
    /// Błąd walidacji konfiguracji.
    InvalidConfig(CatConfigValidationError),
    /// Wskazany model transceivera nie został odnaleziony w rejestrze profili.
    ProfileNotFound {
        /// Nazwa poszukiwanego modelu.
        model: String,
    },
    /// Backend nie jest obsługiwany przez fabrykę.
    UnsupportedBackend(String),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(e) => write!(f, "błąd konfiguracji backendu: {e}"),
            Self::ProfileNotFound { model } => {
                write!(f, "nie odnaleziono profilu modelu radia: '{model}'")
            }
            Self::UnsupportedBackend(b) => write!(f, "nieobsługiwany backend CAT: '{b}'"),
        }
    }
}

impl std::error::Error for FactoryError {}

impl From<CatConfigValidationError> for FactoryError {
    fn from(e: CatConfigValidationError) -> Self {
        Self::InvalidConfig(e)
    }
}

/// Kanoniczna fabryka instancji [`RigBackend`].
#[derive(Debug, Default, Clone, Copy)]
pub struct RigBackendFactory;

impl RigBackendFactory {
    /// Tworzy nowy backend radiowy na podstawie konfiguracji [`RigConfig`].
    ///
    /// # Gwarancje:
    /// - Brak fallbacku na Hamlib przy nieznanych danych.
    /// - Fabryka nie łączy się ze sprzętem ani demonem.
    /// - Zwraca typed error w razie nieprawidłowej konfiguracji.
    pub fn create(config: &RigConfig) -> Result<Box<dyn RigBackend>, FactoryError> {
        Self::create_with_login(config, None)
    }

    /// Jak [`Self::create`], z kontem sieciowym radia Kenwood. Puste konto to łączenie bez
    /// logowania.
    pub fn create_with_login(
        config: &RigConfig,
        login: Option<&KnsLogin>,
    ) -> Result<Box<dyn RigBackend>, FactoryError> {
        config.validate()?;

        match &config.backend {
            RigBackendConfig::Hamlib(cfg) => {
                let backend = HamlibBackend::new(&cfg.host, cfg.port);
                Ok(Box::new(backend))
            }
            RigBackendConfig::Flrig(cfg) => {
                let backend = FlrigBackend::new(&cfg.host, cfg.port);
                Ok(Box::new(backend))
            }
            RigBackendConfig::Tci(cfg) => {
                let backend = TciBackend::new(&cfg.host, cfg.port);
                Ok(Box::new(backend))
            }
            RigBackendConfig::Icom(cfg) => {
                let (profile, address) = resolve_icom_profile_and_address(cfg);

                let serial_cfg = SerialConfig::new(&cfg.port_name, cfg.baud_rate);
                let backend = IcomCiVBackend::new(serial_cfg, profile, Some(address));
                Ok(Box::new(backend))
            }
            RigBackendConfig::Kenwood(cfg) => {
                let profile = if cfg.model.trim().is_empty() {
                    create_custom_kenwood_profile("TS-Custom", 115_200)
                } else {
                    find_profile_by_model(&cfg.model)
                        .cloned()
                        .unwrap_or_else(|| create_custom_kenwood_profile(&cfg.model, 115_200))
                };

                match &cfg.transport {
                    KenwoodTransportConfig::Serial {
                        port_name,
                        baud_rate,
                    } => {
                        let serial_cfg = SerialConfig::new(port_name, *baud_rate);
                        let backend = KenwoodBackend::new_serial(serial_cfg, profile);
                        Ok(Box::new(backend))
                    }
                    KenwoodTransportConfig::Lan { host, port } => {
                        let mut lan_cfg = KenwoodLanConfig::new(host);
                        lan_cfg.port = *port;
                        lan_cfg.model_id = Some(profile.model_id.to_string());
                        if let Some(login) = login.filter(|login| !login.account.is_empty()) {
                            lan_cfg = lan_cfg.with_credentials(&login.account, &login.password);
                        }
                        let backend = KenwoodBackend::new_lan(lan_cfg, profile);
                        Ok(Box::new(backend))
                    }
                }
            }
            RigBackendConfig::Yaesu(cfg) => {
                let profile = if cfg.model.trim().is_empty() {
                    create_custom_yaesu_profile("FT-Custom", cfg.baud_rate)
                } else {
                    find_profile_by_model(&cfg.model)
                        .cloned()
                        .unwrap_or_else(|| create_custom_yaesu_profile(&cfg.model, cfg.baud_rate))
                };

                let serial_cfg = SerialConfig::new(&cfg.port_name, cfg.baud_rate);
                let backend = YaesuBackend::new_serial(serial_cfg, profile);
                Ok(Box::new(backend))
            }
            RigBackendConfig::Elecraft(cfg) => {
                let profile = if cfg.model.trim().is_empty() {
                    ELECRAFT_K3_PROFILE.clone()
                } else {
                    find_elecraft_profile(&cfg.model)
                        .cloned()
                        .unwrap_or_else(|| ELECRAFT_K3_PROFILE.clone())
                };

                match &cfg.transport {
                    ElecraftTransportConfig::Serial {
                        port_name,
                        baud_rate,
                    } => {
                        let serial_cfg = SerialConfig::new(port_name, *baud_rate);
                        let conn = ElecraftConnection::Serial(serial_cfg);
                        let backend = ElecraftBackend::new(conn, profile);
                        Ok(Box::new(backend))
                    }
                    ElecraftTransportConfig::Tcp { host, port } => {
                        let mut tcp_cfg = ElecraftTcpConfig::default();
                        tcp_cfg.host.clone_from(host);
                        tcp_cfg.port = *port;
                        let conn = ElecraftConnection::Tcp(tcp_cfg);
                        let backend = ElecraftBackend::new(conn, profile);
                        Ok(Box::new(backend))
                    }
                }
            }
            RigBackendConfig::FlexRadio(cfg) => {
                let mut flex_config = match &cfg.connection {
                    FlexRadioConnectionConfig::AutoDiscovery => {
                        let mut c = FlexRadioConfig::default();
                        c.host.clear();
                        c.auto_discover = true;
                        c
                    }
                    FlexRadioConnectionConfig::Manual { host, port } => {
                        let mut c = FlexRadioConfig::default();
                        c.host.clone_from(host);
                        c.port = *port;
                        c
                    }
                };

                if let Some(slice_idx) = cfg.slice_id {
                    flex_config.preferred_slice = Some(FlexSliceId(slice_idx));
                }

                let backend = FlexRadioBackend::new(flex_config, cfg.model.as_deref());
                Ok(Box::new(backend))
            }
        }
    }
}

fn resolve_icom_profile_and_address(
    cfg: &crate::cat::config::IcomConfig,
) -> (crate::cat::native::profile::RigModelProfile, u8) {
    if cfg.model.trim().is_empty() {
        (
            create_custom_icom_profile("IC-Custom", cfg.civ_address, cfg.baud_rate),
            cfg.civ_address,
        )
    } else if let Some(profile) = find_profile_by_model(&cfg.model) {
        // Respektuj ręcznie ustawiony adres CI-V operatora (w tym jawne 0x94 na innym modelu).
        // Domyślny adres z profilu stosuj wyłącznie dla niezmienionego domyślnego 0x94.
        let address = if cfg.civ_address_explicit {
            cfg.civ_address
        } else {
            profile
                .default_ci_v_address
                .filter(|_| cfg.civ_address == 0x94)
                .unwrap_or(cfg.civ_address)
        };
        (profile.clone(), address)
    } else {
        let address = if cfg.civ_address_explicit {
            cfg.civ_address
        } else {
            CiV::default_address(&cfg.model)
                .filter(|_| cfg.civ_address == 0x94)
                .unwrap_or(cfg.civ_address)
        };
        (
            create_custom_icom_profile(&cfg.model, address, cfg.baud_rate),
            address,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::config::IcomConfig;
    use crate::cat::native::icom::codec::IcomCiVCodec;

    #[test]
    fn icom_factory_honors_custom_civ_address_for_registered_model() {
        let cfg = IcomConfig {
            port_name: "COM3".to_string(),
            baud_rate: 19200,
            civ_address: 0x95,
            civ_address_explicit: true,
            model: "IC-7300".to_string(),
        };
        let (profile, address) = resolve_icom_profile_and_address(&cfg);
        assert_eq!(profile.model_id, "IC-7300");
        assert_eq!(address, 0x95);

        let default_7610 = IcomConfig {
            model: "IC-7610".to_string(),
            ..IcomConfig::default()
        };
        let (profile_7610, address_7610) = resolve_icom_profile_and_address(&default_7610);
        assert_eq!(profile_7610.model_id, "IC-7610");
        assert_eq!(address_7610, 0x98);

        // Ręcznie ustawione 0x94 na IC-7610 (np. zmiana adresu w menu radia) nie może
        // zostać po cichu nadpisane przez domyślne 0x98 z profilu.
        let explicit_94_on_7610 = IcomConfig {
            port_name: "COM3".to_string(),
            baud_rate: 19200,
            civ_address: 0x94,
            civ_address_explicit: true,
            model: "IC-7610".to_string(),
        };
        let (profile_explicit, address_explicit) =
            resolve_icom_profile_and_address(&explicit_94_on_7610);
        assert_eq!(profile_explicit.model_id, "IC-7610");
        assert_eq!(address_explicit, 0x94);
    }

    #[test]
    fn yaesu_ftx1_resolves_registered_profile_in_factory() {
        use crate::cat::config::{RigBackendConfig, RigConfig, YaesuConfig};
        use crate::cat::routing::RigId;

        let profile = find_profile_by_model("FTX-1").expect("FTX-1 profile must be registered");
        assert_eq!(profile.model_id, "FTX-1");
        assert_eq!(profile.frequency_digits(), 9);

        let rig = RigConfig {
            id: RigId::new("ftx1-1").unwrap(),
            enabled: true,
            display_name: "Yaesu FTX-1".to_string(),
            poll_interval_ms: 200,
            command_timeout_ms: 1500,
            backend: RigBackendConfig::Yaesu(YaesuConfig {
                port_name: "COM7".to_string(),
                baud_rate: 38400,
                model: "FTX-1".to_string(),
            }),
        };
        let backend = RigBackendFactory::create(&rig).expect("FTX-1 backend creation");
        assert_eq!(backend.kind(), crate::cat::backend::CatBackendKind::Yaesu);
    }

    #[test]
    fn icom_custom_profile_preserves_known_model_identity() {
        let cfg = IcomConfig {
            model: "IC-7760".to_string(),
            ..IcomConfig::default()
        };
        let (profile, address) = resolve_icom_profile_and_address(&cfg);
        assert_eq!(profile.model_id, "IC-7760");
        assert_eq!(address, 0xB2);
        assert!(IcomCiVCodec::supports_data_mode(profile.model_id));
    }
}
