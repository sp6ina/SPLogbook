// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Typy domenowe architektury sterowania transceiverem (CAT).
//!
//! Moduł definiuje podstawowe kontrakty danych, poleceń i błędów CAT:
//! - [`RigState`]: pełny stan transceivera,
//! - [`RigCommand`]: domenowe polecenia sterowania radiem,
//! - [`RigCapabilities`]: deklaracja obsługiwanych funkcji backendu,
//! - [`RigError`]: typowany błąd operacji CAT z obsługą i18n,
//! - [`RigStatus`]: agregat bieżącego stanu radia i ostatniego błędu.

use crate::cat::backend::CatBackendKind;
use crate::core::i18n::{Msg, key};

/// Pełny stan transceivera.
///
/// Wartości początkowe znaczą „radio tego nie podało” (`v1.6.0` 7A): częstotliwość `0`, pusta
/// emisja, puste VFO, pusty opis S-metra i moc `0`. Puste `tx_vfo` znaczy, że nie wiadomo, czy
/// split jest włączony ([`RigState::split_known`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RigState {
    pub frequency_hz: u64,
    pub mode: String,
    pub passband_hz: u32,
    pub vfo: String,    // np. "VFOA", "VFOB", "Main", "Sub"
    pub tx_vfo: String, // VFO używane do nadawania w trybie Split
    pub split_enabled: bool,
    pub tx_frequency_hz: Option<u64>, // Częstotliwość nadawania w trybie Split
    pub s_meter_dbm: f32,             // Sygnał S-Metra w dBm (lub S9+dB)
    pub s_meter_unit: String,         // np. "S9+10dB" lub "S7"
    pub rf_power_watts: f32,          // Moc wyjściowa w Watach
    pub ptt: bool,
    pub rit_hz: i32, // Przesunięcie RIT w Hz
    pub xit_hz: i32, // Przesunięcie XIT w Hz
    pub connected: bool,
}

impl Default for RigState {
    fn default() -> Self {
        Self {
            frequency_hz: 0,
            mode: String::new(),
            passband_hz: 0,
            vfo: String::new(),
            tx_vfo: String::new(),
            split_enabled: false,
            tx_frequency_hz: None,
            s_meter_dbm: -100.0,
            s_meter_unit: String::new(),
            rf_power_watts: 0.0,
            ptt: false,
            rit_hz: 0,
            xit_hz: 0,
            connected: false,
        }
    }
}

/// Częstotliwości VFO A i B podane przez radio; `0` to nieznana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VfoPair {
    pub a: u64,
    pub b: u64,
}

impl VfoPair {
    #[must_use]
    pub fn get(self, vfo_b: bool) -> u64 {
        if vfo_b { self.b } else { self.a }
    }

    pub fn set(&mut self, vfo_b: bool, hz: u64) {
        if vfo_b {
            self.b = hz;
        } else {
            self.a = hz;
        }
    }
}

/// Co radio umie zrobić pod przyciskiem „⇄ A/B”.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VfoButton {
    /// Opis poleceń radia nie podaje ani wyboru VFO, ani zamiany.
    #[default]
    Unavailable,
    /// Odbiór przechodzi na drugie VFO.
    Select,
    /// VFO A i B wymieniają się częstotliwością.
    Swap,
}

/// Czy nazwa VFO oznacza drugie VFO (`VFOB`, `Sub`).
#[must_use]
pub fn is_vfo_b(name: &str) -> bool {
    name.to_ascii_uppercase().contains('B')
}

/// Które z dwóch VFO wybiera nazwa z polecenia: `true` to drugie. `None` dla nazw, które nie
/// wskazują żadnego z nich (`VFOC`, `MEM`, `VFO`).
#[must_use]
pub fn vfo_choice(name: &str) -> Option<bool> {
    match name.trim().to_ascii_uppercase().as_str() {
        "VFOA" | "A" | "MAIN" => Some(false),
        "VFOB" | "B" | "SUB" => Some(true),
        _ => None,
    }
}

/// Radio nie powiedziało, na którym VFO odbiera, a polecenie od tego zależy.
pub(crate) fn unknown_vfo() -> RigError {
    RigError::Protocol {
        detail: "the radio did not tell which VFO it receives on, so nothing was changed"
            .to_string(),
    }
}

/// Błąd zmiany, po której split został wyłączony: operator musi to wiedzieć. Zerwane łącze
/// zachowuje swój rodzaj, bo od niego zależy ponowne łączenie.
pub(crate) fn split_went_off(error: RigError) -> RigError {
    match error {
        RigError::Protocol { .. } | RigError::Rejected { .. } => RigError::Protocol {
            detail: format!("{error}; split is now off"),
        },
        other => other,
    }
}

impl RigState {
    /// Częstotliwość odbioru to częstotliwość VFO, na którym radio odbiera. Drugie VFO jest
    /// częstotliwością nadawania tylko przy włączonym splicie. Gdy radio nie powiedziało, na
    /// którym VFO odbiera, obie częstotliwości są nieznane.
    pub fn show_vfos(&mut self, vfos: VfoPair) {
        if self.vfo.is_empty() {
            self.frequency_hz = 0;
            self.tx_frequency_hz = None;
            return;
        }
        self.frequency_hz = vfos.get(self.on_vfo_b());
        let transmit = vfos.get(!self.on_vfo_b());
        self.tx_frequency_hz = (self.split_enabled && transmit > 0).then_some(transmit);
    }

    /// Czy radio podało, na którym VFO nadaje.
    #[must_use]
    pub fn split_known(&self) -> bool {
        !self.tx_vfo.is_empty()
    }

    /// Czy radio odbiera na VFO B.
    #[must_use]
    pub fn on_vfo_b(&self) -> bool {
        self.vfo == "VFOB"
    }

    /// Zapisuje split podany przez radio razem z VFO nadawczym.
    pub fn note_split(&mut self, enabled: bool) {
        self.split_enabled = enabled;
        self.tx_vfo = if enabled == self.on_vfo_b() {
            "VFOA".to_string()
        } else {
            "VFOB".to_string()
        };
    }

    /// Zapisuje VFO odbiorcze podane przez radio.
    pub fn note_vfo(&mut self, vfo_b: bool) {
        self.vfo = if vfo_b { "VFOB" } else { "VFOA" }.to_string();
        if self.split_known() {
            self.note_split(self.split_enabled);
        }
    }

    /// Nowa sesja: to, co radio podało wcześniej, mogło się zmienić bez wiedzy programu.
    pub fn forget_readings(&mut self) {
        *self = Self {
            ptt: self.ptt,
            connected: self.connected,
            ..Self::default()
        };
    }
}

/// Spot DX do wyświetlenia na panoramie odbiornika SDR (TCI, FlexRadio).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanadapterSpot {
    pub callsign: String,
    pub rx_hz: u64,
    /// Częstotliwość nadawania przy pracy split.
    pub tx_hz: Option<u64>,
    /// Emisja ze spotu (`CW`, `SSB`, `FT8`…), jeśli znana.
    pub mode: Option<String>,
    /// Kolor znaku w formacie ARGB.
    pub color_argb: u32,
    pub spotter: String,
    pub comment: String,
    /// Po tylu sekundach radio samo usuwa spot (0 = bez limitu), jeśli to obsługuje.
    pub lifetime_secs: u32,
}

/// Najdłuższy dopuszczalny token emisji (`PKTUSB`, `ECSSUSB`, `MSK144`…).
pub const MAX_MODE_TOKEN_LEN: usize = 12;

/// Nazwy VFO dokumentowane przez Hamlib (`rigctld`), w ich kanonicznej pisowni.
pub const VFO_TOKENS: [&str; 10] = [
    "VFOA", "VFOB", "VFOC", "currVFO", "VFO", "MEM", "Main", "Sub", "TX", "RX",
];

/// Waliduje token emisji, zanim trafi do protokołu radia (B-08).
///
/// Token jest wstawiany do protokołów, które rozdzielają polecenia znakami `\n`
/// (rigctld, SmartSDR) albo `;` (TCI). Dopuszczalne są wyłącznie wielkie litery ASCII,
/// cyfry i `-`, od 1 do [`MAX_MODE_TOKEN_LEN`] znaków. Zwraca token po `trim` i zamianie
/// na wielkie litery.
pub fn validate_mode_token(mode: &str) -> Result<String, RigError> {
    let token = mode.trim().to_ascii_uppercase();
    let valid = !token.is_empty()
        && token.len() <= MAX_MODE_TOKEN_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(token)
    } else {
        Err(RigError::Protocol {
            detail: format!(
                "invalid mode token {:?}: only A-Z, 0-9 and '-' are allowed (1-{MAX_MODE_TOKEN_LEN} characters)",
                mode.escape_debug().to_string()
            ),
        })
    }
}

/// Waliduje nazwę VFO, zanim trafi do protokołu radia (B-08).
///
/// Dopuszczalne są wyłącznie nazwy z [`VFO_TOKENS`] (bez rozróżniania wielkości liter);
/// wynikiem jest pisownia kanoniczna Hamlib.
pub fn validate_vfo_token(vfo: &str) -> Result<&'static str, RigError> {
    let token = vfo.trim();
    VFO_TOKENS
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(token))
        .ok_or_else(|| RigError::Protocol {
            detail: format!(
                "invalid VFO {:?}: allowed values are {}",
                vfo.escape_debug().to_string(),
                VFO_TOKENS.join(", ")
            ),
        })
}

/// Domenowe polecenia sterowania transceiverem.
#[derive(Debug, Clone, PartialEq)]
pub enum RigCommand {
    SetFrequency(u64),
    SetSplitFrequency(u64),
    SetMode {
        mode: String,
        passband_hz: u32,
    },
    SetPassband(u32),
    SetSplit {
        enabled: bool,
        tx_vfo: String,
    },
    SetPtt(bool),
    SetVfo(String),
    /// VFO A i B wymieniają się częstotliwością ([`VfoButton::Swap`]).
    SwapVfo,
    SetRit(i32),
    SetXit(i32),
    SetPower(f32),
    /// Nanosi spot na panoramę odbiornika SDR.
    ShowSpot(Box<PanadapterSpot>),
    /// Usuwa z panoramy wszystkie spoty.
    ClearSpots,
    /// Nadaje tekst enkoderem CW radia (TCI `cw_macros`, SmartSDR `cwx send`). Tekst
    /// kluczuje nadajnik, więc [`crate::cat::hub::RigHub`] przepuszcza go tylko wtedy,
    /// gdy arbiter TX przyjąłby żądanie nadawania tego radia.
    SendCw(String),
    /// Natychmiast przerywa nadawanie CW i czyści bufor enkodera radia. Nigdy nie jest
    /// blokowane przez arbiter TX.
    StopCw,
    /// Prędkość enkodera CW radia w WPM.
    SetCwSpeed(u8),
}

/// Deklaracja możliwości technicznych danego backendu CAT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RigCapabilities {
    pub frequency: bool,
    pub mode: bool,
    pub passband: bool,
    pub split: bool,
    pub split_frequency: bool,
    pub ptt: bool,
    pub vfo: bool,
    pub vfo_button: VfoButton,
    pub rit: bool,
    pub xit: bool,
    pub power: bool,
    pub s_meter: bool,
    /// Wyświetlanie spotów DX na panoramie (SDR).
    pub spots: bool,
}

impl RigCapabilities {
    pub const ALL: Self = Self {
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
        spots: true,
    };

    pub const NONE: Self = Self {
        frequency: false,
        mode: false,
        passband: false,
        split: false,
        split_frequency: false,
        ptt: false,
        vfo: false,
        vfo_button: crate::cat::rig::VfoButton::Unavailable,
        rit: false,
        xit: false,
        power: false,
        s_meter: false,
        spots: false,
    };

    pub const fn all() -> Self {
        Self::ALL
    }

    pub const fn none() -> Self {
        Self::NONE
    }

    /// Sprawdza, czy backend obsługuje dane polecenie domenowe.
    pub fn supports(&self, command: &RigCommand) -> bool {
        match command {
            RigCommand::SetFrequency(_) => self.frequency,
            RigCommand::SetSplitFrequency(_) => self.split_frequency,
            RigCommand::SetMode { .. } => self.mode,
            RigCommand::SetPassband(_) => self.passband,
            RigCommand::SetSplit { .. } => self.split,
            // Kluczowanie CW przez CAT steruje nadajnikiem tak jak PTT; backend bez enkodera
            // CW odpowiada `Unsupported`.
            RigCommand::SetPtt(_)
            | RigCommand::SendCw(_)
            | RigCommand::StopCw
            | RigCommand::SetCwSpeed(_) => self.ptt,
            RigCommand::SetVfo(_) => self.vfo,
            RigCommand::SwapVfo => self.vfo_button == VfoButton::Swap,
            RigCommand::SetRit(_) => self.rit,
            RigCommand::SetXit(_) => self.xit,
            RigCommand::SetPower(_) => self.power,
            RigCommand::ShowSpot(_) | RigCommand::ClearSpots => self.spots,
        }
    }
}

/// Typowane błędy podsystemu CAT.
#[derive(Debug, Clone, PartialEq)]
pub enum RigError {
    Unsupported {
        backend: CatBackendKind,
        command: &'static str,
    },
    NotConnected,
    Busy,
    ServiceStopped,
    Connect {
        endpoint: String,
        detail: String,
    },
    Timeout {
        endpoint: String,
        operation: &'static str,
    },
    Rejected {
        code: i32,
    },
    Protocol {
        detail: String,
    },
    /// Radio odpowiada, ale nie wpuszcza bez poprawnego logowania.
    Login {
        endpoint: String,
        problem: LoginProblem,
    },
}

/// Opis odmowy splitu w FlexRadio: program nie ma drugiego własnego slice'a.
pub const NO_SECOND_SLICE: &str = "split needs a second slice opened by this program";

/// Dlaczego radio nie wpuściło programu. Kolejna próba z tymi samymi danymi nic nie zmieni.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginProblem {
    /// Radio wymaga konta i hasła, a program ich nie ma.
    Required,
    /// Radio odrzuciło konto albo hasło.
    Refused,
}

impl LoginProblem {
    #[must_use]
    pub fn msg(self, endpoint: &str) -> Msg {
        Msg::new(match self {
            Self::Required => key::CAT_ERR_LOGIN_REQUIRED,
            Self::Refused => key::CAT_ERR_LOGIN_REFUSED,
        })
        .arg("endpoint", endpoint)
    }
}

impl RigError {
    /// Kłopot z logowaniem, jeśli to on jest przyczyną.
    #[must_use]
    pub fn login_problem(&self) -> Option<LoginProblem> {
        match self {
            Self::Login { problem, .. } => Some(*problem),
            _ => None,
        }
    }

    /// Zwraca zlokalizowany komunikat błędu dla warstwy prezentacji (UI/toasty).
    pub fn msg(&self) -> Msg {
        match self {
            Self::Unsupported { backend, command } => Msg::new(key::CAT_ERR_UNSUPPORTED)
                .arg("backend", backend.label())
                .arg("command", *command),
            Self::NotConnected => Msg::new(key::CAT_ERR_NOT_CONNECTED),
            Self::Busy => Msg::new(key::CAT_ERR_BUSY),
            Self::ServiceStopped => Msg::new(key::CAT_ERR_STOPPED),
            Self::Connect { endpoint, detail } => Msg::new(key::CAT_ERR_CONNECT)
                .arg("endpoint", endpoint)
                .arg("detail", detail),
            Self::Timeout {
                endpoint,
                operation,
            } => Msg::new(key::CAT_ERR_TIMEOUT)
                .arg("operation", *operation)
                .arg("endpoint", endpoint),
            Self::Rejected { code } => Msg::new(key::CAT_ERR_REJECTED).arg("code", code),
            Self::Protocol { detail } => Msg::new(key::CAT_ERR_PROTOCOL).arg("detail", detail),
            Self::Login { endpoint, problem } => problem.msg(endpoint),
        }
    }
}

impl std::fmt::Display for RigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported { backend, command } => {
                write!(
                    f,
                    "CAT backend '{}' does not support command: {command}",
                    backend.as_str()
                )
            }
            Self::NotConnected => write!(f, "CAT is not connected"),
            Self::Busy => write!(f, "CAT command queue is full"),
            Self::ServiceStopped => write!(f, "CAT service has been stopped"),
            Self::Connect { endpoint, detail } => {
                write!(f, "cannot connect to CAT endpoint '{endpoint}': {detail}")
            }
            Self::Timeout {
                endpoint,
                operation,
            } => {
                write!(f, "CAT operation '{operation}' timed out for '{endpoint}'")
            }
            Self::Rejected { code } => {
                write!(f, "CAT command rejected with error code {code}")
            }
            Self::Protocol { detail } => {
                write!(f, "CAT protocol error: {detail}")
            }
            Self::Login { endpoint, problem } => match problem {
                LoginProblem::Required => {
                    write!(
                        f,
                        "radio '{endpoint}' requires a network account and password"
                    )
                }
                LoginProblem::Refused => {
                    write!(
                        f,
                        "radio '{endpoint}' refused the network account or password"
                    )
                }
            },
        }
    }
}

impl std::error::Error for RigError {}

/// Bieżący status radia łączący odczytany stan i ostatni błąd.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RigStatus {
    pub state: RigState,
    pub last_error: Option<RigError>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::i18n::Language;

    #[test]
    fn mode_tokens_allow_only_protocol_safe_characters() {
        for (raw, expected) in [
            ("usb", "USB"),
            (" PKTUSB ", "PKTUSB"),
            ("MSK144", "MSK144"),
            ("JT9-1", "JT9-1"),
        ] {
            assert_eq!(validate_mode_token(raw).unwrap(), expected);
        }
        for raw in [
            "",
            "USB\nT 1",
            "USB;trx:0,true",
            "USB|xmit 1",
            "USB filter_lo=1",
            "UŚB",
            "ABCDEFGHIJKLM",
            "US\rB",
        ] {
            assert!(validate_mode_token(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn vfo_tokens_are_the_documented_hamlib_names() {
        assert_eq!(validate_vfo_token("vfoa").unwrap(), "VFOA");
        assert_eq!(validate_vfo_token("CURRVFO").unwrap(), "currVFO");
        assert_eq!(validate_vfo_token(" main ").unwrap(), "Main");
        for raw in ["", "VFOA\nT 1", "VFOA;", "A", "VFOD", "VFOB|xmit"] {
            assert!(validate_vfo_token(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn spot_commands_need_the_spots_capability() {
        let show = RigCommand::ShowSpot(Box::new(PanadapterSpot {
            callsign: "SP9ABC".to_string(),
            rx_hz: 14_025_000,
            tx_hz: None,
            mode: None,
            color_argb: 0,
            spotter: String::new(),
            comment: String::new(),
            lifetime_secs: 0,
        }));
        for command in [show, RigCommand::ClearSpots] {
            assert!(RigCapabilities::ALL.supports(&command));
            assert!(!RigCapabilities::NONE.supports(&command));
            let only_frequency = RigCapabilities {
                frequency: true,
                ..RigCapabilities::NONE
            };
            assert!(!only_frequency.supports(&command));
        }
    }

    #[test]
    fn cw_commands_need_the_ptt_capability() {
        for command in [
            RigCommand::SendCw("CQ".to_string()),
            RigCommand::StopCw,
            RigCommand::SetCwSpeed(24),
        ] {
            assert!(RigCapabilities::ALL.supports(&command));
            assert!(!RigCapabilities::NONE.supports(&command));
            let ptt_only = RigCapabilities {
                ptt: true,
                ..RigCapabilities::NONE
            };
            assert!(ptt_only.supports(&command));
            let spots_only = RigCapabilities {
                spots: true,
                ..RigCapabilities::NONE
            };
            assert!(!spots_only.supports(&command));
        }
    }

    #[test]
    fn rig_state_default_is_unknown() {
        let state = RigState::default();
        assert_eq!(state.frequency_hz, 0);
        assert_eq!(state.mode, "");
        assert_eq!(state.passband_hz, 0);
        assert_eq!(state.vfo, "");
        assert!(!state.split_known());
        assert!(!state.split_enabled);
        assert_eq!(state.tx_frequency_hz, None);
        assert_eq!(state.s_meter_dbm, -100.0);
        assert_eq!(state.s_meter_unit, "");
        assert_eq!(state.rf_power_watts, 0.0);
        assert!(!state.ptt);
        assert_eq!(state.rit_hz, 0);
        assert_eq!(state.xit_hz, 0);
        assert!(!state.connected);
    }

    #[test]
    fn capabilities_support_matrix() {
        let all_caps = RigCapabilities::ALL;
        let none_caps = RigCapabilities::NONE;
        let default_caps = RigCapabilities::default();
        assert_eq!(none_caps, default_caps);

        let commands = [
            RigCommand::SetFrequency(14_074_000),
            RigCommand::SetSplitFrequency(14_075_000),
            RigCommand::SetMode {
                mode: "USB".to_string(),
                passband_hz: 2400,
            },
            RigCommand::SetPassband(500),
            RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            },
            RigCommand::SetPtt(true),
            RigCommand::SetVfo("VFOA".to_string()),
            RigCommand::SetRit(50),
            RigCommand::SetXit(-50),
            RigCommand::SetPower(50.0),
        ];

        for cmd in &commands {
            assert!(
                all_caps.supports(cmd),
                "RigCapabilities::ALL should support {cmd:?}"
            );
            assert!(
                !none_caps.supports(cmd),
                "RigCapabilities::NONE should not support {cmd:?}"
            );
        }

        let matrix = [
            (
                RigCapabilities {
                    frequency: true,
                    ..RigCapabilities::NONE
                },
                &commands[0],
            ),
            (
                RigCapabilities {
                    split_frequency: true,
                    ..RigCapabilities::NONE
                },
                &commands[1],
            ),
            (
                RigCapabilities {
                    mode: true,
                    ..RigCapabilities::NONE
                },
                &commands[2],
            ),
            (
                RigCapabilities {
                    passband: true,
                    ..RigCapabilities::NONE
                },
                &commands[3],
            ),
            (
                RigCapabilities {
                    split: true,
                    ..RigCapabilities::NONE
                },
                &commands[4],
            ),
            (
                RigCapabilities {
                    ptt: true,
                    ..RigCapabilities::NONE
                },
                &commands[5],
            ),
            (
                RigCapabilities {
                    vfo: true,
                    ..RigCapabilities::NONE
                },
                &commands[6],
            ),
            (
                RigCapabilities {
                    rit: true,
                    ..RigCapabilities::NONE
                },
                &commands[7],
            ),
            (
                RigCapabilities {
                    xit: true,
                    ..RigCapabilities::NONE
                },
                &commands[8],
            ),
            (
                RigCapabilities {
                    power: true,
                    ..RigCapabilities::NONE
                },
                &commands[9],
            ),
        ];

        for (target_caps, target_cmd) in &matrix {
            for candidate_cmd in &commands {
                if candidate_cmd == *target_cmd {
                    assert!(
                        target_caps.supports(candidate_cmd),
                        "Expected target capability to support {candidate_cmd:?}"
                    );
                } else {
                    assert!(
                        !target_caps.supports(candidate_cmd),
                        "Expected target capability to reject {candidate_cmd:?}"
                    );
                }
            }
        }

        // Test composite profile (e.g. subset without split/rit/xit/power)
        let basic_caps = RigCapabilities {
            frequency: true,
            mode: true,
            ptt: true,
            s_meter: true,
            ..RigCapabilities::NONE
        };
        assert!(basic_caps.supports(&commands[0]));
        assert!(basic_caps.supports(&commands[2]));
        assert!(basic_caps.supports(&commands[5]));
        assert!(!basic_caps.supports(&commands[1]));
        assert!(!basic_caps.supports(&commands[3]));
        assert!(!basic_caps.supports(&commands[4]));
        assert!(!basic_caps.supports(&commands[6]));
        assert!(!basic_caps.supports(&commands[7]));
        assert!(!basic_caps.supports(&commands[8]));
        assert!(!basic_caps.supports(&commands[9]));
    }

    #[test]
    fn rig_error_messages_have_no_placeholders() {
        let errors = [
            RigError::Unsupported {
                backend: CatBackendKind::Hamlib,
                command: "SetSplit",
            },
            RigError::NotConnected,
            RigError::Busy,
            RigError::ServiceStopped,
            RigError::Connect {
                endpoint: "127.0.0.1:4532".to_string(),
                detail: "connection refused".to_string(),
            },
            RigError::Timeout {
                endpoint: "127.0.0.1:4532".to_string(),
                operation: "get_freq",
            },
            RigError::Rejected { code: -1 },
            RigError::Protocol {
                detail: "invalid response".to_string(),
            },
        ];

        let languages = Language::ALL;

        let placeholder_names = [
            "{backend}",
            "{command}",
            "{endpoint}",
            "{detail}",
            "{operation}",
            "{code}",
        ];

        for err in &errors {
            for lang in languages {
                let rendered = err.msg().text(lang);
                assert!(
                    !rendered.is_empty(),
                    "Error message for {err:?} in {lang:?} is empty"
                );
                for placeholder in &placeholder_names {
                    assert!(
                        !rendered.contains(placeholder),
                        "Rendered error message for {err:?} in {lang:?} contains unrendered placeholder '{placeholder}': {rendered}"
                    );
                }
            }
        }
    }

    #[test]
    fn rig_error_display_and_std_error() {
        let errors: [RigError; 8] = [
            RigError::Unsupported {
                backend: CatBackendKind::Hamlib,
                command: "SetPower",
            },
            RigError::NotConnected,
            RigError::Busy,
            RigError::ServiceStopped,
            RigError::Connect {
                endpoint: "127.0.0.1:4532".to_string(),
                detail: "connection reset".to_string(),
            },
            RigError::Timeout {
                endpoint: "127.0.0.1:4532".to_string(),
                operation: "poll",
            },
            RigError::Rejected { code: 42 },
            RigError::Protocol {
                detail: "unexpected EOF".to_string(),
            },
        ];

        for err in &errors {
            let display = format!("{err}");
            assert_ne!(display, "");
            let std_err: &dyn std::error::Error = err;
            assert_eq!(std_err.to_string(), display);
        }
    }

    #[test]
    fn rig_status_default() {
        let status = RigStatus::default();
        assert_eq!(status.state, RigState::default());
        assert_eq!(status.last_error, None);
    }
}
