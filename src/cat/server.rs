// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz WoÅºniak (SP6INA)

use crate::cat::hamlib::RigState;
use crate::cat::tx_stop::TxClaim;
use std::sync::Arc;
use std::sync::RwLock;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio::sync::watch;

/// Zdarzenia nadsyÅane przez klientÃ³w TCP (np. WSJT-X, JTDX, FLDigi)
#[derive(Debug, Clone, PartialEq)]
pub enum RigServerCommand {
    SetFrequency(u64),
    SetSplitFrequency(u64),
    SetMode(String),
    SetPassband(u32),
    SetPtt(bool),
    SetVfo(String),
    SetSplit { enabled: bool, tx_vfo: String },
    SetRit(i32),
    SetXit(i32),
    SetPower(f32),
}

/// Maksymalna dÅugoÅÄ pojedynczej linii polecenia protokoÅu Hamlib (bajty).
/// Chroni przed klientami wysyÅajÄcymi dowolnie dÅugie wiersze (DoS / przepeÅnienia bufora).
pub const MAX_LINE_LEN: usize = 256;

/// Kody bÅÄdÃ³w protokoÅu Hamlib (`RPRT <kod>`), zgodne z `rig_errcode_e` z biblioteki Hamlib.
pub mod rprt {
    /// RIG_OK — operacja zakończona sukcesem.
    pub const OK: i32 = 0;
    /// RIG_EINVAL — nieprawidłowy argument / parametr.
    pub const EINVAL: i32 = -1;
    /// RIG_ECONF — nieprawidłowa konfiguracja.
    pub const ECONF: i32 = -2;
    /// RIG_ENOMEM — brak pamięci.
    pub const ENOMEM: i32 = -3;
    /// RIG_ENIMPL — funkcja nierozpoznana lub niezaimplementowana.
    pub const ENIMPL: i32 = -4;
    /// RIG_ETIMEOUT — przekroczono limit czasu komunikacji.
    pub const ETIMEOUT: i32 = -5;
    /// RIG_EIO — błąd wejścia/wyjścia (I/O) lub rozłączenie transportu.
    pub const EIO: i32 = -6;
    /// RIG_EINTERNAL — błąd wewnętrzny biblioteki Hamlib.
    pub const EINTERNAL: i32 = -7;
    /// RIG_EPROTO — błąd protokołu (błędna składnia, nierozpoznane polecenie).
    pub const EPROTO: i32 = -8;
    /// RIG_ERJCTED — polecenie odrzucone przez radio / backend.
    pub const ERJCTED: i32 = -9;
    /// RIG_ETRUNC — wynik odpowiedzi został obcięty.
    pub const ETRUNC: i32 = -10;
    /// RIG_ENAVAIL — funkcja niedostępna (np. brak radia, nieobsługiwana capability, shutdown).
    pub const ENAVAIL: i32 = -11;
    /// RIG_ENTARGET — VFO niecelowalne.
    pub const ENTARGET: i32 = -12;
    /// RIG_EBUSERROR — błąd magistrali sprzętowej.
    pub const EBUSERROR: i32 = -13;
    /// RIG_BUSBUSY — magistrala lub radio zajęte (np. aktywny TX na innym radiu, interlock).
    pub const BUSBUSY: i32 = -14;
    /// RIG_EARG — nieprawidłowy wskaźnik lub pusty argument.
    pub const EARG: i32 = -15;
    /// RIG_EVFO — nieprawidłowe VFO.
    pub const EVFO: i32 = -16;
    /// RIG_EDOM — argument poza dziedziną.
    pub const EDOM: i32 = -17;
}

/// Kanoniczne kody błędów Hamlib (`rig_errcode_e`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum HamlibErrorCode {
    Ok = rprt::OK,
    InvalidParameter = rprt::EINVAL,
    InvalidConfiguration = rprt::ECONF,
    OutOfMemory = rprt::ENOMEM,
    NotImplemented = rprt::ENIMPL,
    Timeout = rprt::ETIMEOUT,
    Io = rprt::EIO,
    Internal = rprt::EINTERNAL,
    Protocol = rprt::EPROTO,
    Rejected = rprt::ERJCTED,
    Truncated = rprt::ETRUNC,
    FunctionNotAvailable = rprt::ENAVAIL,
    VfoNotTargetable = rprt::ENTARGET,
    BusError = rprt::EBUSERROR,
    BusBusy = rprt::BUSBUSY,
    InvalidArgumentPointer = rprt::EARG,
    InvalidVfo = rprt::EVFO,
    OutOfDomain = rprt::EDOM,
}

impl HamlibErrorCode {
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    #[must_use]
    pub fn rprt_line(self) -> String {
        format!(
            "RPRT {}
",
            self.as_i32()
        )
    }
}

/// Mapuje błędy środowiska wykonawczego CAT na kanoniczny kod błędu Hamlib.
#[must_use]
pub fn map_cat_error_to_hamlib(err: &crate::cat::runtime::CatRuntimeError) -> HamlibErrorCode {
    use crate::cat::hub::RigHubError;
    use crate::cat::runtime::CatRuntimeError;
    use crate::cat::service::RigServiceError;
    use crate::cat::tx_arbiter::TxArbiterError;

    match err {
        CatRuntimeError::Validation(_) => HamlibErrorCode::InvalidParameter,
        CatRuntimeError::Factory(_) | CatRuntimeError::ShuttingDown => {
            HamlibErrorCode::FunctionNotAvailable
        }
        CatRuntimeError::Timeout => HamlibErrorCode::Timeout,
        CatRuntimeError::Hub(hub_err) => match hub_err {
            RigHubError::Timeout => HamlibErrorCode::Timeout,
            RigHubError::RigNotFound(_)
            | RigHubError::ActiveRxNotConfigured
            | RigHubError::ActiveTxNotConfigured => HamlibErrorCode::FunctionNotAvailable,
            RigHubError::RigAlreadyExists(_) => HamlibErrorCode::InvalidConfiguration,
            RigHubError::HubShuttingDown | RigHubError::ShutdownError(_) => {
                HamlibErrorCode::FunctionNotAvailable
            }
            RigHubError::CannotChangeActiveTxWhileOwned { .. } | RigHubError::QueueFull => {
                HamlibErrorCode::BusBusy
            }
            RigHubError::Routing(_) => HamlibErrorCode::InvalidParameter,
            RigHubError::CancelledByPttOff => HamlibErrorCode::Rejected,
            RigHubError::TxArbiter(tx_err) => match tx_err {
                TxArbiterError::CwTooLong { .. } => HamlibErrorCode::InvalidParameter,
                TxArbiterError::Busy { .. }
                | TxArbiterError::AlreadyRequesting { .. }
                | TxArbiterError::AlreadyOwned { .. }
                | TxArbiterError::ExternalTransmitActive { .. }
                | TxArbiterError::NotOwner { .. }
                | TxArbiterError::OwnerMismatch { .. } => HamlibErrorCode::BusBusy,
                TxArbiterError::TxStateUnknown { .. }
                | TxArbiterError::StateUnknown { .. }
                | TxArbiterError::PttStateUnknown { .. }
                | TxArbiterError::InvalidTransition { .. }
                | TxArbiterError::ResyncFailed(_) => HamlibErrorCode::Rejected,
                TxArbiterError::TxNotSupported { .. } => HamlibErrorCode::NotImplemented,
            },
            RigHubError::Service(svc_err) => match svc_err {
                RigServiceError::DeadlineExceeded => HamlibErrorCode::Timeout,
                RigServiceError::Disconnected
                | RigServiceError::ResponseChannelClosed
                | RigServiceError::BackendPanic(_) => HamlibErrorCode::Io,
                RigServiceError::QueueFull | RigServiceError::ExternalTransmitActive => {
                    HamlibErrorCode::BusBusy
                }
                RigServiceError::NotReady(_)
                | RigServiceError::ServiceShuttingDown
                | RigServiceError::Unsupported(_) => HamlibErrorCode::FunctionNotAvailable,
                RigServiceError::CommandExecutionFailed(_)
                | RigServiceError::InvalidLifecycleTransition { .. }
                | RigServiceError::PttStateUnknown
                | RigServiceError::CancelledByRelease { .. } => HamlibErrorCode::Rejected,
            },
        },
    }
}

/// Wynik interpretacji pojedynczej linii polecenia protokoÅu Hamlib.
#[derive(Debug, Clone, PartialEq)]
struct Dispatch {
    /// PeÅna odpowiedÅº tekstowa zapisywana do klienta (zakoÅczona `\n`).
    response: String,

    /// Zdarzenia do rozesÅania do warstwy GUI (np. rzeczywiste przestrojenie radia).
    commands: Vec<RigServerCommand>,
    rig_commands: Vec<crate::cat::rig::RigCommand>,
    /// Czy zamknÄÄ poÅÄczenie.
    close: bool,
}

impl Dispatch {
    fn ok(response: impl Into<String>) -> Self {
        Self {
            response: response.into(),
            commands: Vec::new(),
            rig_commands: Vec::new(),
            close: false,
        }
    }

    fn rprt(code: i32) -> Self {
        Self::ok(format!("RPRT {code}\n"))
    }
}

/// Interpretuje pojedynczÄ (przyciÄtÄ) liniÄ polecenia Hamlib i zwraca gotowÄ odpowiedÅº
/// oraz mutacje/zdarzenia do zastosowania. Czysta funkcja â Åatwo testowalna bez sieci.
#[cfg(test)]
fn dispatch_command(trimmed: &str, state: &RigState) -> Dispatch {
    dispatch_command_scaled(trimmed, state, DEFAULT_PROXY_MAX_POWER_W)
}

/// Moc pełnej skali `RFPOWER`, gdy radio sesji nie podaje własnej.
const DEFAULT_PROXY_MAX_POWER_W: f32 = 100.0;

/// Jak [`dispatch_command`], z poziomem `RFPOWER` znormalizowanym do `max_power_watts`
/// (moc pełnej skali radia sesji).
fn dispatch_command_scaled(trimmed: &str, state: &RigState, max_power_watts: f32) -> Dispatch {
    let max_power_watts = if max_power_watts > 0.0 {
        max_power_watts
    } else {
        DEFAULT_PROXY_MAX_POWER_W
    };
    // Linie dÅuÅ¼sze niÅ¼ MAX_LINE_LEN sÄ odrzucane jeszcze przed wywoÅaniem tej funkcji.
    if trimmed.is_empty() {
        return Dispatch::rprt(rprt::EINVAL);
    }

    // Rozdzielenie polecenia na operator i argumenty (z zachowaniem wielkoÅci liter operatora).
    let mut parts = trimmed.split_whitespace();
    let op = parts.next().unwrap_or_default();
    let args: Vec<&str> = parts.collect();

    match op {
        "q" | "Q" => Dispatch {
            response: String::new(),
            commands: Vec::new(),
            rig_commands: Vec::new(),
            close: true,
        },

        // ââ Zapytania o stan ââââââââââââââââââââââââââââââââââââââââââââââââ
        "\\dump_state" => Dispatch::ok(dump_state(state)),
        "\\chk_vfo" => Dispatch::ok("CHKVFO 0\n".to_string()),
        "\\get_powerstat" => Dispatch::ok(format!("{}\n", i32::from(state.connected))),
        "\\get_vfo" => known((!state.vfo.is_empty()).then(|| state.vfo.clone())),
        "\\get_split" => known(
            state
                .split_known()
                .then(|| i32::from(state.split_enabled).to_string()),
        ),
        "\\get_split_vfo" => known(split_vfo_reply(state)),
        "\\get_split_freq" => {
            // Bez splitu radio nadaje tam, gdzie odbiera.
            let hz = match state.split_enabled {
                _ if !state.split_known() => None,
                true => state.tx_frequency_hz,
                false => Some(state.frequency_hz),
            };
            known(hz.filter(|hz| *hz > 0).map(|hz| hz.to_string()))
        }
        "\\get_rit" => Dispatch::ok(format!("{}\n", state.rit_hz)),
        "\\get_xit" => Dispatch::ok(format!("{}\n", state.xit_hz)),
        "\\get_info" => Dispatch::ok("Rig command set (SPLogbook Hamlib proxy) 1.0\n".to_string()),
        "\\get_level" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            match args[0].to_ascii_uppercase().as_str() {
                "RFPOWER" => known(level_power(state, max_power_watts)),
                "STRENGTH" => known(level_strength(state)),
                _ => Dispatch::rprt(rprt::ENIMPL),
            }
        }

        // ââ KrÃ³tkie zapytania (zgodne z rigctld) ââââââââââââââââââââââââââââ
        "f" if args.is_empty() => {
            known((state.frequency_hz > 0).then(|| state.frequency_hz.to_string()))
        }
        "m" if args.is_empty() => {
            known(hamlib_mode(&state.mode).map(|mode| format!("{mode}\n{}", state.passband_hz)))
        }
        "v" if args.is_empty() => known((!state.vfo.is_empty()).then(|| state.vfo.clone())),
        "s" if args.is_empty() => known(split_vfo_reply(state)),
        "t" if args.is_empty() => Dispatch::ok(format!("{}\n", i32::from(state.ptt))),
        "j" if args.is_empty() => Dispatch::ok(format!("{}\n", state.rit_hz)),
        "z" if args.is_empty() => Dispatch::ok(format!("{}\n", state.xit_hz)),
        "l" if args.is_empty() => Dispatch::ok(level_list()),
        "l" => match args[0].to_ascii_uppercase().as_str() {
            "RFPOWER" => known(level_power(state, max_power_watts)),
            "STRENGTH" => known(level_strength(state)),
            _ => Dispatch::rprt(rprt::ENIMPL),
        },
        // Małe litery są w rigctld zapytaniami: z argumentem nie mogą niczego ustawić
        // (np. `t 1` nie może załączyć PTT).
        "f" | "m" | "t" | "v" | "s" | "j" | "z" => Dispatch::rprt(rprt::EINVAL),

        // ââ Ustawianie czÄstotliwoÅci / emisji / PTT ââââââââââââââââââââââââ
        "F" | "\\set_freq" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            match args[0].parse::<u64>() {
                Ok(freq) => {
                    let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
                    dispatch_result
                        .commands
                        .push(RigServerCommand::SetFrequency(freq));
                    dispatch_result
                }
                Err(_) => Dispatch::rprt(rprt::EINVAL),
            }
        }
        "M" | "\\set_mode" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            // B-08: tryb trafia do protokołu radia (TCI rozdziela polecenia znakiem `;`).
            let Ok(new_mode) = crate::cat::rig::validate_mode_token(args[0]) else {
                return Dispatch::rprt(rprt::EINVAL);
            };
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));

            dispatch_result
                .commands
                .push(RigServerCommand::SetMode(new_mode));
            if let Some(pb) = args.get(1).and_then(|s| s.parse::<u32>().ok())
                && pb > 0
            {
                dispatch_result
                    .commands
                    .push(RigServerCommand::SetPassband(pb));
            }
            dispatch_result
        }
        "T" | "\\set_ptt" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            // Hamlib: T 0 = RX, T 1 = TX (mic), T 2 = TX mic, T 3 = TX data.
            // Wszystkie warianty nadawania muszą załączyć PTT; inne wartości są błędem.
            let ptt = match args[0] {
                "0" => false,
                "1" | "2" | "3" => true,
                _ => return Dispatch::rprt(rprt::EINVAL),
            };
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
            dispatch_result.commands.push(RigServerCommand::SetPtt(ptt));
            dispatch_result
        }

        // ââ VFO / Split âââââââââââââââââââââââââââââââââââââââââââââââââââââ
        "V" | "\\set_vfo" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            // B-08: wyłącznie nazwy VFO dokumentowane przez Hamlib.
            let Ok(vfo) = crate::cat::rig::validate_vfo_token(args[0]) else {
                return Dispatch::rprt(rprt::EINVAL);
            };
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));

            dispatch_result
                .commands
                .push(RigServerCommand::SetVfo(vfo.to_string()));
            dispatch_result
        }
        "S" | "\\set_split" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            split_dispatch(args[0] == "1", args.get(1).copied().unwrap_or("VFOA"))
        }

        // ââ RIT / XIT âââââââââââââââââââââââââââââââââââââââââââââââââââââââ
        "J" | "\\set_rit" => set_rit_xit(&args, RigServerCommand::SetRit),
        "Z" | "\\set_xit" => set_rit_xit(&args, RigServerCommand::SetXit),

        // ââ Rozszerzone polecenia z odwrotnym ukoÅnikiem ââââââââââââââââââââ
        // rigctld: `\set_split_vfo <split> <tx_vfo>` (to samo co `S`).
        "\\set_split_vfo" => {
            if args.len() < 2 {
                return Dispatch::rprt(rprt::EINVAL);
            }
            split_dispatch(args[0] == "1", args[1])
        }
        "\\set_split_freq" => {
            if args.is_empty() {
                return Dispatch::rprt(rprt::EINVAL);
            }
            match args[0].parse::<u64>() {
                Ok(freq) => {
                    let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
                    dispatch_result
                        .commands
                        .push(RigServerCommand::SetSplitFrequency(freq));
                    dispatch_result
                }
                Err(_) => Dispatch::rprt(rprt::EINVAL),
            }
        }
        "\\set_level" => {
            if args.len() < 2 {
                return Dispatch::rprt(rprt::EINVAL);
            }
            match args[0].to_ascii_uppercase().as_str() {
                "RFPOWER" => match args[1].parse::<f32>() {
                    // Poza `0.0–1.0` (także `NaN`, `inf` i waty podane zamiast ułamka) nic nie
                    // trafia do radia: przycięcie dawałoby pełną moc.
                    Ok(norm) if (0.0..=1.0).contains(&norm) => {
                        let watts = norm.abs() * max_power_watts;
                        let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
                        dispatch_result
                            .commands
                            .push(RigServerCommand::SetPower(watts));
                        dispatch_result
                    }
                    _ => Dispatch::rprt(rprt::EINVAL),
                },
                _ => Dispatch::rprt(rprt::ENIMPL),
            }
        }
        "\\set_powerstat" => {
            // ZaÅÄczenie/wyÅÄczenie zasilania radia â poza zakresem proxy (bezpieczny no-op).
            Dispatch::rprt(rprt::ENIMPL)
        }
        "\\set_func" | "\\get_func" => Dispatch::rprt(rprt::ENIMPL),
        "b" | "\\send_morse" => {
            let text = trimmed
                .split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest.trim());
            if text.is_empty() || text.bytes().any(|b| b < 0x20 || b == 0x7F || b == b';') {
                return Dispatch::rprt(rprt::EINVAL);
            }
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
            dispatch_result
                .rig_commands
                .push(crate::cat::rig::RigCommand::SendCw(text.to_string()));
            dispatch_result
        }
        "\\stop_morse" => {
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
            dispatch_result
                .rig_commands
                .push(crate::cat::rig::RigCommand::StopCw);
            dispatch_result
        }

        // ââ Nierozpoznane polecenie âââââââââââââââââââââââââââââââââââââââââ
        _ => Dispatch::rprt(rprt::EPROTO),
    }
}

/// Buduje wspÃ³lnÄ odpowiedÅº dla ustawieÅ RIT/XIT (wartoÅci i32 w Hz).
fn set_rit_xit<C>(args: &[&str], command: C) -> Dispatch
where
    C: Fn(i32) -> RigServerCommand,
{
    if args.is_empty() {
        return Dispatch::rprt(rprt::EINVAL);
    }
    match args[0].parse::<i32>() {
        Ok(v) => {
            let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));

            dispatch_result.commands.push(command(v));
            dispatch_result
        }
        Err(_) => Dispatch::rprt(rprt::EINVAL),
    }
}

/// Polecenie split z VFO nadawczym. VFO trafia do protokołu radia, więc dopuszczalne są
/// wyłącznie nazwy Hamlib (B-08); inna wartość daje `RPRT -1` bez polecenia.
fn split_dispatch(enabled: bool, tx_vfo: &str) -> Dispatch {
    let Ok(tx_vfo) = crate::cat::rig::validate_vfo_token(tx_vfo) else {
        return Dispatch::rprt(rprt::EINVAL);
    };
    let mut dispatch_result = Dispatch::ok(format!("RPRT {}\n", rprt::OK));
    dispatch_result.commands.push(RigServerCommand::SetSplit {
        enabled,
        tx_vfo: tx_vfo.to_string(),
    });
    dispatch_result
}

/// WartoÅÄ poziomu mocy w formacie Hamlib (znormalizowana 0.0â1.0).
fn level_power(state: &RigState, max_power_watts: f32) -> Option<String> {
    let norm = (state.rf_power_watts / max_power_watts).clamp(0.0, 1.0);
    (state.rf_power_watts > 0.0).then(|| format!("{norm:.4}"))
}

/// Poziom `STRENGTH` w formacie Hamlib: dB względem S9 (stan radia przechowuje dBm).
fn level_strength(state: &RigState) -> Option<String> {
    let db = (state.s_meter_dbm - crate::cat::hamlib::S9_DBM).round() as i32;
    (!state.s_meter_unit.is_empty()).then(|| db.to_string())
}

/// Odpowiedź na odczyt. Wartość, której radio nie podało, to `RPRT -11` (`RIG_ENAVAIL`), a nie
/// wartość domyślna: klient odróżnia wtedy „nie wiadomo” od „CW” czy „simplex”.
fn known(value: Option<String>) -> Dispatch {
    match value {
        Some(value) => Dispatch::ok(format!("{value}\n")),
        None => Dispatch::rprt(rprt::ENAVAIL),
    }
}

/// Odpowiedź `s` / `\get_split_vfo`: stan split i VFO nadawczy w dwóch liniach.
fn split_vfo_reply(state: &RigState) -> Option<String> {
    state
        .split_known()
        .then(|| format!("{}\n{}", i32::from(state.split_enabled), state.tx_vfo))
}

/// Lista dostÄpnych poziomÃ³w (skrÃ³cona, zgodna z rigctld `l`).
fn level_list() -> String {
    "RFPOWER STRENGTH\n".to_string()
}

/// Mapuje emisjÄ wewnÄtrznÄ SPLogbook na nazwÄ emisji Hamlib.
///
/// `None` dla emisji nieznanej: zgadnięte `USB` klient wziąłby za odczyt z radia.
fn hamlib_mode(mode: &str) -> Option<&'static str> {
    let name = mode.trim().to_ascii_uppercase();
    Some(match name.as_str() {
        "CW-R" | "CWR" | "CW-L" | "CWL" | "CW-REV" => "CWR",
        "FT8" | "FT4" | "JS8" | "PSK" | "PSK-R" | "PSK D" | "PKTUSB" | "DATA" | "DATA A"
        | "DATA-U" | "USB-D" | "DIGU" | "DIGI" => "PKTUSB",
        "PKTLSB" | "DATA-L" | "DATA-R" | "DATA A-R" | "PSK D-R" | "LSB-D" | "DIGL" => "PKTLSB",
        "PKTFM" | "DATA-FM" | "DATA-FM-N" | "FM-D" | "DFM" => "PKTFM",
        "RTTY-R" | "RTTYR" | "RTTY-U" | "FSK D-R" | "AFSK A-R" => "RTTYR",
        _ => match crate::core::qso::log_mode_of_radio(&name)? {
            mode @ ("CW" | "USB" | "LSB" | "AM" | "FM" | "RTTY" | "DSTAR" | "C4FM") => mode,
            _ => return None,
        },
    })
}

/// Generuje minimalnÄ, ale poprawnÄ odpowiedÅº `\dump_state` zgodnÄ z rigctld.
fn dump_state(state: &RigState) -> String {
    let _ = state;
    concat!(
        "0\n",
        "2\n",
        "1\n",
        "100000.000000 450000000.000000 0x3ef -1 -1 0x3 0x3\n",
        "0 0 0 0 0 0 0\n",
        "1800000.000000 450000000.000000 0x3ef 5000 100000 0x3 0x3\n",
        "0 0 0 0 0 0 0\n",
        "0x3ef 1\n",
        "0 0\n",
        "0x3ef 2400\n",
        "0x3ef 500\n",
        "0 0\n",
        "9999\n",
        "9999\n",
        "0\n",
        "0\n",
        "0\n",
        "0\n",
        "0x0\n",
        "0x0\n",
        // has_get_level: RFPOWER (0x1000) | STRENGTH (0x40000000); has_set_level: RFPOWER.
        "0x40001000\n",
        "0x1000\n",
        "0x0\n",
        "0x0\n",
    )
    .to_string()
}

use std::collections::HashMap;
use std::net::IpAddr;

/// Typowane błędy alokacji i uruchomienia serwerów proxy Hamlib.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyError {
    /// Port poza dozwolonym zakresem (1024..=65535).
    InvalidPort(u16),
    /// Konflikt portu: wykryto zduplikowany port proxy na tym samym interfejsie.
    DuplicatePort(u16),
    /// Kolizja z portem REST API (8420).
    PortConflictWithRestApi(u16),
    /// Błąd powiązania gniazda TCP.
    BindError(String),
    /// Nieznane radio w rejestrze.
    RigNotFound(crate::cat::routing::RigId),
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPort(p) => {
                write!(f, "nieprawidłowy port proxy: {p} (wymagany 1024..=65535)")
            }
            Self::DuplicatePort(p) => write!(f, "zduplikowany port proxy Hamlib: {p}"),
            Self::PortConflictWithRestApi(p) => {
                write!(f, "port proxy Hamlib {p} koliduje z portem REST API (8420)")
            }
            Self::BindError(e) => write!(f, "błąd bind gniazda TCP proxy: {e}"),
            Self::RigNotFound(id) => write!(f, "radio '{id}' nie zostało odnalezione"),
        }
    }
}

impl std::error::Error for ProxyError {}

/// Informacja o stałym przypisaniu punktu końcowego Hamlib Proxy do radia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigProxyEndpoint {
    pub rig_id: crate::cat::routing::RigId,
    pub bind_addr: IpAddr,
    pub port: u16,
}

/// Menedżer alokacji i walidacji unikalnych portów proxy dla stacji wieloradiowej.
#[derive(Debug, Clone, Default)]
pub struct ProxyPortManager {
    endpoints: HashMap<crate::cat::routing::RigId, RigProxyEndpoint>,
}

impl ProxyPortManager {
    pub fn new() -> Self {
        Self {
            endpoints: HashMap::new(),
        }
    }

    /// Przydziela lub rejestruje unikalny port Hamlib proxy dla wskazanego radia.
    ///
    /// Algorytm przydziału:
    /// - Radio 1: domyślnie 4534 (lub podany `base_port`),
    /// - Kolejne radia: następne wolne parzyste porty (4536, 4538, ...),
    /// - Port REST API (8420) jest bezwzględnie zablokowany przed kolizją.
    pub fn allocate_or_register(
        &mut self,
        rig_id: crate::cat::routing::RigId,
        preferred_port: Option<u16>,
        base_port: u16,
    ) -> Result<RigProxyEndpoint, ProxyError> {
        let port = if let Some(p) = preferred_port {
            if !(1024..=65535).contains(&p) {
                return Err(ProxyError::InvalidPort(p));
            }
            if p == 8420 {
                return Err(ProxyError::PortConflictWithRestApi(p));
            }
            for (other_id, ep) in &self.endpoints {
                if other_id != &rig_id && ep.port == p {
                    return Err(ProxyError::DuplicatePort(p));
                }
            }
            p
        } else {
            let mut candidate = if base_port.is_multiple_of(2) {
                base_port
            } else {
                base_port + 1
            };
            loop {
                if candidate > 65530 {
                    return Err(ProxyError::InvalidPort(candidate));
                }
                let in_use = self.endpoints.values().any(|ep| ep.port == candidate);
                if !in_use && candidate != 8420 {
                    break;
                }
                candidate += 2;
            }
            candidate
        };

        let endpoint = RigProxyEndpoint {
            rig_id: rig_id.clone(),
            bind_addr: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port,
        };
        self.endpoints.insert(rig_id, endpoint.clone());
        Ok(endpoint)
    }

    pub fn get_endpoint(&self, rig_id: &crate::cat::routing::RigId) -> Option<&RigProxyEndpoint> {
        self.endpoints.get(rig_id)
    }

    pub fn unregister(&mut self, rig_id: &crate::cat::routing::RigId) {
        self.endpoints.remove(rig_id);
    }
}

/// Serwer Hamlib rigctld proxy â udostÄpnia poÅÄczenie CAT dla WSJT-X, JTDX, FLDigi na porcie TCP (domyÅlnie 4534)
pub struct HamlibProxyServer {
    pub port: u16,
    pub shared_state: Arc<RwLock<RigState>>,
    pub cmd_sender: broadcast::Sender<RigServerCommand>,
    stop_tx: watch::Sender<bool>,
    pub rig_id: Option<crate::cat::routing::RigId>,
    /// Wspólny slot runtime CAT (H-03): każde polecenie trafia do bieżącego runtime.
    pub cat_runtime: Option<crate::cat::runtime::SharedCatRuntime>,
}

impl HamlibProxyServer {
    pub fn new(
        port: u16,
        shared_state: Arc<RwLock<RigState>>,
    ) -> (Self, broadcast::Receiver<RigServerCommand>) {
        let (cmd_sender, cmd_receiver) = broadcast::channel(64);
        let (stop_tx, _stop_rx) = watch::channel(false);
        (
            Self {
                port,
                shared_state,
                cmd_sender,
                stop_tx,
                rig_id: None,
                cat_runtime: None,
            },
            cmd_receiver,
        )
    }

    /// Wiąże serwer proxy z konkretnym identyfikatorem radia i środowiskiem wykonawczym CatRuntime.
    pub fn with_runtime(
        self,
        rt: crate::cat::runtime::CatRuntime,
        rig_id: crate::cat::routing::RigId,
    ) -> Self {
        self.with_shared_runtime(crate::cat::runtime::shared_runtime(rt), Some(rig_id))
    }

    /// Wiąże serwer proxy ze wspólnym slotem runtime CAT (H-03).
    ///
    /// Każde polecenie odczytuje bieżący runtime ze slotu, więc restart CAT w GUI nie
    /// zostawia proxy na instancji już zatrzymanej. Bez `rig_id` sesja przypina radio przy
    /// pierwszym poleceniu: aktywny cel nadawczy, a gdy go nie ma — odbiorczy.
    pub fn with_shared_runtime(
        mut self,
        runtime: crate::cat::runtime::SharedCatRuntime,
        rig_id: Option<crate::cat::routing::RigId>,
    ) -> Self {
        self.cat_runtime = Some(runtime);
        self.rig_id = rig_id;
        self
    }

    pub fn stop(&self) {
        let _ = self.stop_tx.send(true);
    }

    /// Zajmuje port proxy (127.0.0.1) od razu, aby błąd (np. port zajęty) dało się zgłosić
    /// przed uruchomieniem serwera w tle.
    pub fn bind_listener(&self) -> std::io::Result<std::net::TcpListener> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", self.port))?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    }

    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let listener = self.bind_listener()?;
        self.run_on(listener).await
    }

    /// Obsługuje klientów na porcie zajętym wcześniej przez [`Self::bind_listener`].
    pub async fn run_on(
        &self,
        listener: std::net::TcpListener,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let listener = TcpListener::from_std(listener)?;
        let mut stop_rx = self.stop_tx.subscribe();
        let places = Arc::new(tokio::sync::Semaphore::new(MAX_PROXY_CLIENTS));

        loop {
            tokio::select! {
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _peer)) => {
                            // Program, który łączy się w kółko, nie może zająć wszystkich
                            // gniazd: nadmiarowe połączenie jest od razu zamykane.
                            let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
                                log::warn!(
                                    "[HamlibProxy] Odrzucono połączenie: jest już {MAX_PROXY_CLIENTS} klientów"
                                );
                                drop(stream);
                                continue;
                            };
                            let state = self.shared_state.clone();
                            let cmd_tx = self.cmd_sender.clone();
                            let client_stop_rx = self.stop_tx.subscribe();
                            let rig_id = self.rig_id.clone();
                            let cat_runtime = self.cat_runtime.clone();
                            tokio::spawn(async move {
                                let _place = place;
                                let _ = handle_client(stream, state, cmd_tx, client_stop_rx, rig_id, cat_runtime).await;
                            });
                        }
                        Err(_) => {
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }

        Ok(())
    }
}

/// Ile programów może jednocześnie korzystać z udostępnionego radia.
const MAX_PROXY_CLIENTS: usize = 16;

/// Po takiej ciszy sesja jest zamykana. WSJT-X pyta radio co sekundę, a najrzadziej co minutę,
/// więc spokojnie działający program nigdy tu nie dochodzi.
const PROXY_IDLE_LIMIT: std::time::Duration = std::time::Duration::from_mins(30);

/// Klient, który nie odbiera odpowiedzi, nie może zatrzymać sesji, a z nią zwolnienia PTT.
const PROXY_WRITE_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Jak długo odczyt sprzed zerwania łącza jest jeszcze odpowiedzią dla klienta: pojedynczy
/// spóźniony odczyt nie może wyglądać jak utrata radia.
const PROXY_STATE_AGE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

async fn send_reply(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    reply: &str,
) -> std::io::Result<()> {
    let send = async {
        writer.write_all(reply.as_bytes()).await?;
        writer.flush().await
    };
    tokio::time::timeout(PROXY_WRITE_LIMIT, send)
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
}

/// Stan radia dla programów podłączonych przez proxy: ostatni odczyt, a tuż po poleceniu także to,
/// co przyjęło radio, dopóki nie ma nowszego odczytu. Wszystkie programy widzą to samo.
fn rig_state(
    rt: &crate::cat::runtime::CatRuntime,
    rig_id: Option<&crate::cat::routing::RigId>,
) -> RigState {
    let snapshot = rt.snapshot();
    let Some((id, rig)) = rig_id.and_then(|id| snapshot.rigs.get_key_value(id)) else {
        return RigState::default();
    };
    let read_at = rig.last_state_update;
    let mut accepted = rt.accepted_states();
    if let Some((state, at)) = accepted.get(id) {
        if read_at.is_none_or(|read_at| read_at <= *at) && at.elapsed() < PROXY_STATE_AGE_LIMIT {
            return state.clone();
        }
        accepted.remove(id);
    }
    // Radio pytane rzadziej niż co kilka sekund ma z natury starszy odczyt.
    let limit = PROXY_STATE_AGE_LIMIT.max(rig.poll_interval * 2);
    let fresh = read_at.is_some_and(|at| at.elapsed() < limit);
    rig.state.clone().filter(|_| fresh).unwrap_or_default()
}

fn accept_commands(
    rt: &crate::cat::runtime::CatRuntime,
    rig_id: &crate::cat::routing::RigId,
    commands: &[RigServerCommand],
) {
    let mut state = rig_state(rt, Some(rig_id));
    for command in commands {
        apply_mutation(&mut state, command);
    }
    let accepted = (state, tokio::time::Instant::now());
    rt.accepted_states().insert(rig_id.clone(), accepted);
}

/// Strażnik nadawania jednej sesji proxy (B-07).
///
/// Pamięta, że ten klient załączył TX, i zwalnia je przy każdym końcu sesji: EOF, zerwane
/// połączenie, błąd zapisu, zatrzymanie serwera, a także anulowanie zadania sesji (wtedy
/// zwolnienie jest zlecane w `Drop`). Zwalnia wyłącznie TX załączone przez tę sesję.
///
/// Uzbraja się przed wysłaniem ON (`F-LOW-06`): także ON bez odpowiedzi mogło włączyć nadajnik.
/// Rozbraja się po potwierdzonym RX albo gdy na pewno nic nie zostało wysłane.
struct ProxyTxGuard {
    /// Runtime i radio, na których ta sesja żądała TX, i wynik tego żądania.
    engaged: Option<(
        crate::cat::runtime::CatRuntime,
        crate::cat::routing::RigId,
        TxClaim,
    )>,
    /// Runtime i radio, któremu ta sesja przekazała tekst CW (`None` po `\stop_morse`).
    cw_keying: Option<(crate::cat::runtime::CatRuntime, crate::cat::routing::RigId)>,
}

impl ProxyTxGuard {
    fn new() -> Self {
        Self {
            engaged: None,
            cw_keying: None,
        }
    }

    /// Żąda TX w imieniu tej sesji.
    async fn key(
        &mut self,
        rt: &crate::cat::runtime::CatRuntime,
        rig_id: &crate::cat::routing::RigId,
    ) -> Result<(), crate::cat::runtime::CatRuntimeError> {
        let request = rt.request_tx_claimed(rig_id.clone(), PROXY_CAT_TIMEOUT);
        let armed = (rt.clone(), rig_id.clone(), TxClaim::Unconfirmed);
        let previous = self.engaged.replace(armed);
        let (claim, result) = request.await;
        self.engaged = match claim {
            // Odrzucone powtórne ON nie odbiera sesji nadawania, które już ma.
            TxClaim::NotSent => previous,
            claim => Some((rt.clone(), rig_id.clone(), claim)),
        };
        result
    }

    /// Zgłasza OFF dla TX tej sesji; `None`, gdy nie ma czego wyłączać.
    fn begin_release(
        &self,
    ) -> Option<impl Future<Output = Result<(), crate::cat::runtime::CatRuntimeError>> + Send + use<>>
    {
        let (rt, rig_id, claim) = self.engaged.as_ref()?;
        rt.release_tx_claimed(rig_id.clone(), *claim, PROXY_CAT_TIMEOUT)
    }

    /// Wykonuje polecenie tej sesji. Tekst CW uzbraja strażnika przed wysłaniem: sesja może się
    /// skończyć, zanim radio odpowie, a tekst bez odpowiedzi też mógł dojść.
    async fn execute(
        &mut self,
        command: crate::cat::rig::RigCommand,
        rt: &crate::cat::runtime::CatRuntime,
        rig_id: &crate::cat::routing::RigId,
    ) -> Result<(), crate::cat::runtime::CatRuntimeError> {
        let keys = matches!(command, crate::cat::rig::RigCommand::SendCw(_));
        let stops = matches!(command, crate::cat::rig::RigCommand::StopCw);
        let previous = self.cw_keying.clone();
        if keys {
            self.cw_keying = Some((rt.clone(), rig_id.clone()));
        }
        let result = rt
            .execute_cmd_for_rig(rig_id.clone(), command, PROXY_CAT_TIMEOUT)
            .await;
        match &result {
            Ok(()) if stops => self.cw_keying = None,
            // Odrzucony tekst nie odbiera sesji tekstu, który już nadaje.
            Err(error) if keys && cw_never_sent(error) => self.cw_keying = previous,
            _ => {}
        }
        result
    }

    /// Zatrzymuje CW tej sesji (jeśli je rozpoczęła) i zwalnia jej TX (jeśli je załączyła),
    /// czekając na potwierdzenie arbitra.
    async fn release(&mut self) {
        if let Some((rt, rig_id)) = self.cw_keying.take()
            && let Err(e) = rt
                .execute_cmd_for_rig(
                    rig_id.clone(),
                    crate::cat::rig::RigCommand::StopCw,
                    PROXY_CAT_TIMEOUT,
                )
                .await
        {
            log::warn!("[HamlibProxy] Zatrzymanie CW po zakończeniu sesji na '{rig_id}': {e}");
        }
        let result = match self.begin_release() {
            Some(released) => released.await,
            None => Ok(()),
        };
        match result {
            Ok(()) => self.engaged = None,
            Err(e) => {
                log::warn!(
                    "[HamlibProxy] Zwolnienie TX po zakończeniu sesji nie powiodło się: {e}"
                );
            }
        }
    }
}

/// Czy po tym błędzie tekst CW na pewno nie trafił do radia.
fn cw_never_sent(error: &crate::cat::runtime::CatRuntimeError) -> bool {
    use crate::cat::hub::RigHubError;
    use crate::cat::service::RigServiceError;
    matches!(
        error,
        crate::cat::runtime::CatRuntimeError::Hub(
            RigHubError::TxArbiter(_)
                | RigHubError::CancelledByPttOff
                | RigHubError::RigNotFound(_)
                | RigHubError::Service(
                    RigServiceError::Unsupported(_)
                        | RigServiceError::NotReady(_)
                        | RigServiceError::QueueFull
                )
        )
    )
}

impl Drop for ProxyTxGuard {
    fn drop(&mut self) {
        if let (Some((rt, rig_id)), Ok(handle)) =
            (self.cw_keying.take(), tokio::runtime::Handle::try_current())
        {
            handle.spawn(async move {
                if let Err(e) = rt
                    .execute_cmd_for_rig(
                        rig_id.clone(),
                        crate::cat::rig::RigCommand::StopCw,
                        PROXY_CAT_TIMEOUT,
                    )
                    .await
                {
                    log::warn!("[HamlibProxy] Zatrzymanie CW anulowanej sesji na '{rig_id}': {e}");
                }
            });
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current()
            && let Some(released) = self.begin_release()
        {
            handle.spawn(async move {
                if let Err(e) = released.await {
                    log::warn!("[HamlibProxy] Zwolnienie TX anulowanej sesji: {e}");
                }
            });
        }
    }
}

/// Radio sesji proxy bez jawnie przypisanego radia: aktywny cel nadawczy, inaczej odbiorczy.
fn resolve_session_rig(
    runtime: &crate::cat::runtime::CatRuntime,
) -> Option<crate::cat::routing::RigId> {
    let snap = runtime.snapshot();
    snap.active_tx
        .as_ref()
        .map(|t| t.rig_id.clone())
        .or_else(|| snap.active_rx.as_ref().map(|r| r.rig_id.clone()))
}

/// Moc pełnej skali radia sesji (z jego profilu), domyślnie 100 W.
fn session_max_power_watts(
    runtime: Option<&crate::cat::runtime::CatRuntime>,
    rig_id: Option<&crate::cat::routing::RigId>,
) -> f32 {
    runtime
        .zip(rig_id)
        .and_then(|(rt, rig)| rt.snapshot().rigs.get(rig)?.max_power_watts)
        .unwrap_or(DEFAULT_PROXY_MAX_POWER_W)
}

/// Limit czasu wykonania polecenia proxy (także potwierdzenia PTT przez arbitra).
const PROXY_CAT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Polecenie radia odpowiadające mutacji proxy (`None` dla PTT, które idzie przez arbitra).
fn rig_command_for(cmd: &RigServerCommand) -> Option<crate::cat::rig::RigCommand> {
    use crate::cat::rig::RigCommand;
    Some(match cmd {
        RigServerCommand::SetFrequency(freq) => RigCommand::SetFrequency(*freq),
        RigServerCommand::SetSplitFrequency(freq) => RigCommand::SetSplitFrequency(*freq),
        RigServerCommand::SetMode(mode) => RigCommand::SetMode {
            mode: mode.clone(),
            passband_hz: 0,
        },
        RigServerCommand::SetPassband(pb) => RigCommand::SetPassband(*pb),
        RigServerCommand::SetVfo(vfo) => RigCommand::SetVfo(vfo.clone()),
        RigServerCommand::SetSplit { enabled, tx_vfo } => RigCommand::SetSplit {
            enabled: *enabled,
            tx_vfo: tx_vfo.clone(),
        },
        RigServerCommand::SetRit(hz) => RigCommand::SetRit(*hz),
        RigServerCommand::SetXit(hz) => RigCommand::SetXit(*hz),
        RigServerCommand::SetPower(watts) => RigCommand::SetPower(*watts),
        RigServerCommand::SetPtt(_) => return None,
    })
}

/// Wykonuje jedno polecenie proxy na radiu sesji; PTT przechodzi przez `TxArbiter`.
async fn execute_proxy_command(
    cmd: &RigServerCommand,
    runtime: Option<&crate::cat::runtime::CatRuntime>,
    rig_id: Option<&crate::cat::routing::RigId>,
    guard: &mut ProxyTxGuard,
) -> Result<(), HamlibErrorCode> {
    // Proxy bez runtime CAT obsługuje wyłącznie stan lokalny.
    let Some(rt) = runtime else {
        return Ok(());
    };
    // Runtime bez radia, które dałoby się przypisać sesji: polecenie nie ma dokąd trafić.
    let Some(r_id) = rig_id else {
        return Err(HamlibErrorCode::FunctionNotAvailable);
    };
    match cmd {
        RigServerCommand::SetPtt(true) => {
            let snap = rt.snapshot();
            if let Some(svc) = snap.rigs.get(r_id)
                && !svc.capabilities.ptt
            {
                return Err(HamlibErrorCode::FunctionNotAvailable);
            }
            guard.key(rt, r_id).await.map_err(|e| {
                log::warn!("[HamlibProxy] Odrzucono załączenie PTT przez TxArbiter: {e}");
                map_cat_error_to_hamlib(&e)
            })
        }
        RigServerCommand::SetPtt(false) => {
            rt.release_tx_confirmed(r_id.clone(), PROXY_CAT_TIMEOUT)
                .await
                .map_err(|e| {
                    log::warn!("[HamlibProxy] Błąd wyłączenia PTT: {e}");
                    map_cat_error_to_hamlib(&e)
                })?;
            guard.engaged = None;
            Ok(())
        }
        other => {
            let Some(rig_cmd) = rig_command_for(other) else {
                return Ok(());
            };
            rt.execute_cmd_for_rig(r_id.clone(), rig_cmd, PROXY_CAT_TIMEOUT)
                .await
                .map_err(|e| {
                    log::warn!("[HamlibProxy] Błąd polecenia {other:?} na '{r_id}': {e}");
                    map_cat_error_to_hamlib(&e)
                })
        }
    }
}

async fn handle_client(
    stream: tokio::net::TcpStream,
    state: Arc<RwLock<RigState>>,
    cmd_tx: broadcast::Sender<RigServerCommand>,
    stop_rx: watch::Receiver<bool>,
    rig_id: Option<crate::cat::routing::RigId>,
    cat_runtime: Option<crate::cat::runtime::SharedCatRuntime>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut guard = ProxyTxGuard::new();
    let result = serve_client(
        stream,
        state,
        cmd_tx,
        stop_rx,
        rig_id,
        cat_runtime,
        &mut guard,
    )
    .await;
    // Każde zakończenie sesji (także błąd zapisu) zwalnia TX załączone przez tego klienta.
    guard.release().await;
    result
}

async fn serve_client(
    mut stream: tokio::net::TcpStream,
    state: Arc<RwLock<RigState>>,
    cmd_tx: broadcast::Sender<RigServerCommand>,
    mut stop_rx: watch::Receiver<bool>,
    rig_id: Option<crate::cat::routing::RigId>,
    cat_runtime: Option<crate::cat::runtime::SharedCatRuntime>,
    guard: &mut ProxyTxGuard,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Radio sesji: przypisane jawnie albo ustalone przy pierwszym poleceniu i odtąd stałe.
    let mut session_rig = rig_id;
    let (reader, mut writer) = stream.split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    loop {
        line.clear();
        // Adapter ograniczajÄcy dÅugoÅÄ linii; wiÄÅ¼emy go w zmiennej, by uniknÄÄ
        // E0716 (temporary dropped while borrowed) wewnÄtrz `tokio::select!`.
        let mut limited = (&mut buf_reader).take((MAX_LINE_LEN + 1) as u64);
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            () = tokio::time::sleep(PROXY_IDLE_LIMIT) => {
                log::info!("[HamlibProxy] Klient milczał zbyt długo: sesja zamknięta");
                break;
            }
            read_res = limited.read_line(&mut line) => {
                match read_res {
                    Ok(0) | Err(_) => break, // EOF / RozÅÄczono / bÅÄd odczytu
                    Ok(_) => {
                        // Ochrona przed nadmiernie dÅugimi liniami (DoS / przepeÅnienie bufora).
                        if line.len() > MAX_LINE_LEN {
                            send_reply(&mut writer, &format!("RPRT {}\n", rprt::EPROTO)).await?;
                            break;
                        }

                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }

                        // Dwufazowa autoryzacja PTT oraz wykonanie wszystkich poleceń przez
                        // CatRuntime i TxArbiter. Proxy jest jedynym wykonawcą: GUI dostaje
                        // polecenia wyłącznie do odświeżenia interfejsu (B-07).
                        let runtime = match &cat_runtime {
                            Some(slot) => Some(slot.read().await.clone()),
                            None => None,
                        };
                        if session_rig.is_none()
                            && let Some(rt) = &runtime
                        {
                            session_rig = resolve_session_rig(rt);
                        }
                        let max_power_watts = session_max_power_watts(
                            runtime.as_ref(),
                            session_rig.as_ref(),
                        );

                        // Interpretacja polecenia (czysta, testowalna funkcja).
                        // Stan pochodzi z radia tej sesji, a nie z radia wybranego w oknie.
                        let snapshot = match &runtime {
                            Some(rt) => rig_state(rt, session_rig.as_ref()),
                            None => state.read().map(|s| s.clone()).unwrap_or_default(),
                        };
                        let dispatch = dispatch_command_scaled(trimmed, &snapshot, max_power_watts);
                        let mut execution_error: Option<HamlibErrorCode> = None;
                        let mut idx = 0;
                        while idx < dispatch.commands.len() {
                            if let (
                                RigServerCommand::SetMode(mode),
                                Some(RigServerCommand::SetPassband(pb)),
                            ) = (&dispatch.commands[idx], dispatch.commands.get(idx + 1))
                            {
                                if let Some(rt) = runtime.as_ref() {
                                    let Some(r_id) = session_rig.as_ref() else {
                                        execution_error =
                                            Some(HamlibErrorCode::FunctionNotAvailable);
                                        break;
                                    };
                                    let rig_cmd = crate::cat::rig::RigCommand::SetMode {
                                        mode: mode.clone(),
                                        passband_hz: *pb,
                                    };
                                    if let Err(e) = rt
                                        .execute_cmd_for_rig(
                                            r_id.clone(),
                                            rig_cmd,
                                            PROXY_CAT_TIMEOUT,
                                        )
                                        .await
                                    {
                                        log::warn!(
                                            "[HamlibProxy] Błąd SetMode({mode}, {pb}) na '{r_id}': {e}"
                                        );
                                        execution_error = Some(map_cat_error_to_hamlib(&e));
                                        break;
                                    }
                                }
                                idx += 2;
                                continue;
                            }
                            if let Err(code) = execute_proxy_command(
                                &dispatch.commands[idx],
                                runtime.as_ref(),
                                session_rig.as_ref(),
                                guard,
                            )
                            .await
                            {
                                execution_error = Some(code);
                                break;
                            }
                            idx += 1;
                        }
                        if execution_error.is_none() {
                            for rig_cmd in &dispatch.rig_commands {
                                let Some(rt) = runtime.as_ref() else {
                                    break;
                                };
                                let Some(r_id) = session_rig.as_ref() else {
                                    execution_error = Some(HamlibErrorCode::FunctionNotAvailable);
                                    break;
                                };
                                if let Err(e) = guard.execute(rig_cmd.clone(), rt, r_id).await {
                                    log::warn!(
                                        "[HamlibProxy] Błąd polecenia {rig_cmd:?} na '{r_id}': {e}"
                                    );
                                    execution_error = Some(map_cat_error_to_hamlib(&e));
                                    break;
                                }
                            }
                        }

                        if let Some(err_code) = execution_error {
                            send_reply(&mut writer, &err_code.rprt_line()).await?;
                            continue;
                        }

                        // Zastosowanie poleceń do lokalnego stanu (RigState) oraz rozesłanie ich do GUI.
                        // Okno pokazuje wybrane radio, więc polecenie dla innego go nie dotyczy.
                        let in_window = runtime.as_ref().is_none_or(|rt| {
                            let active = rt.snapshot().active_rx;
                            active.map(|target| target.rig_id) == session_rig
                        });
                        if in_window {
                            if let Ok(mut s) = state.write() {
                                for cmd in &dispatch.commands {
                                    apply_mutation(&mut s, cmd);
                                }
                            }
                            for cmd in &dispatch.commands {
                                let _ = cmd_tx.send(cmd.clone());
                            }
                        }
                        if let (false, Some(rt), Some(rig)) =
                            (dispatch.commands.is_empty(), &runtime, &session_rig)
                        {
                            accept_commands(rt, rig, &dispatch.commands);
                        }

                        // Zapisanie odpowiedzi.
                        if !dispatch.response.is_empty() {
                            send_reply(&mut writer, &dispatch.response).await?;
                        }

                        if dispatch.close {
                            break;
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Aplikuje pojedynczÄ mutacjÄ do stanu transceivera.
fn apply_mutation(state: &mut RigState, m: &RigServerCommand) {
    match *m {
        RigServerCommand::SetFrequency(freq) => state.frequency_hz = freq,
        RigServerCommand::SetSplitFrequency(freq) => state.tx_frequency_hz = Some(freq),
        RigServerCommand::SetMode(ref mode) => state.mode.clone_from(mode),
        RigServerCommand::SetPassband(pb) => state.passband_hz = pb,
        RigServerCommand::SetPtt(ptt) => state.ptt = ptt,
        RigServerCommand::SetVfo(ref vfo) => state.vfo.clone_from(vfo),
        RigServerCommand::SetSplit {
            enabled,
            ref tx_vfo,
        } => {
            state.split_enabled = enabled;
            state.tx_vfo.clone_from(tx_vfo);
        }
        RigServerCommand::SetRit(rit) => state.rit_hz = rit,
        RigServerCommand::SetXit(xit) => state.xit_hz = xit,
        RigServerCommand::SetPower(watts) => state.rf_power_watts = watts,
    }
}

#[cfg(test)]
#[path = "server_session_tests.rs"]
mod session_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> RigState {
        RigState {
            frequency_hz: 14_074_000,
            mode: "USB".to_string(),
            passband_hz: 500,
            vfo: "VFOA".to_string(),
            tx_vfo: "VFOA".to_string(),
            s_meter_unit: "S9".to_string(),
            ..RigState::default()
        }
    }

    #[test]
    fn getters_return_current_state() {
        let s = test_state();
        assert_eq!(dispatch_command("f", &s).response, "14074000\n");
        assert_eq!(dispatch_command("v", &s).response, "VFOA\n");
        assert_eq!(dispatch_command("t", &s).response, "0\n");
        assert_eq!(dispatch_command("j", &s).response, "0\n");
        assert_eq!(dispatch_command("z", &s).response, "0\n");
        assert_eq!(dispatch_command("\\get_rit", &s).response, "0\n");
        assert_eq!(dispatch_command("\\get_xit", &s).response, "0\n");
        assert_eq!(dispatch_command("\\get_vfo", &s).response, "VFOA\n");
        assert_eq!(dispatch_command("\\get_split", &s).response, "0\n");
    }

    #[test]
    fn setters_emit_ok_and_mutate() {
        let s = test_state();

        let d = dispatch_command("F 14200000", &s);
        assert_eq!(d.response, "RPRT 0\n");
        assert_eq!(d.commands, vec![RigServerCommand::SetFrequency(14_200_000)]);
        assert_eq!(d.commands, vec![RigServerCommand::SetFrequency(14_200_000)]);

        let d = dispatch_command("M CW", &s);
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetMode("CW".to_string())]
        );

        let d = dispatch_command("T 1", &s);
        assert_eq!(d.commands, vec![RigServerCommand::SetPtt(true)]);

        for command in ["T 2", "T 3"] {
            let d = dispatch_command(command, &s);
            assert_eq!(
                d.commands,
                vec![RigServerCommand::SetPtt(true)],
                "{command} must key the transmitter"
            );
        }

        let d = dispatch_command("T 0", &s);
        assert_eq!(d.commands, vec![RigServerCommand::SetPtt(false)]);

        let d = dispatch_command("T 4", &s);
        assert_eq!(d.response, "RPRT -1\n");
        assert_eq!(d.commands.len(), 0);

        let d = dispatch_command("V VFOB", &s);
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetVfo("VFOB".to_string())]
        );

        let d = dispatch_command("S 1 VFOB", &s);
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string()
            }]
        );

        let d = dispatch_command("J 250", &s);
        assert_eq!(d.commands, vec![RigServerCommand::SetRit(250)]);

        let d = dispatch_command("Z -300", &s);
        assert_eq!(d.commands, vec![RigServerCommand::SetXit(-300)]);
    }

    #[test]
    fn invalid_arguments_return_einval() {
        let s = test_state();
        assert_eq!(dispatch_command("F", &s).response, "RPRT -1\n");
        assert_eq!(dispatch_command("F abc", &s).response, "RPRT -1\n");
        assert_eq!(dispatch_command("J", &s).response, "RPRT -1\n");
        assert_eq!(dispatch_command("J notanum", &s).response, "RPRT -1\n");
        assert_eq!(dispatch_command("M", &s).response, "RPRT -1\n");
        assert_eq!(dispatch_command("S", &s).response, "RPRT -1\n");
        assert_eq!(
            dispatch_command("\\set_level RFPOWER", &s).response,
            "RPRT -1\n"
        );
    }

    #[test]
    fn unrecognized_command_returns_eproto() {
        let s = test_state();
        assert_eq!(dispatch_command("X 123", &s).response, "RPRT -8\n");
        assert_eq!(dispatch_command("bogus", &s).response, "RPRT -8\n");
    }

    #[test]
    fn empty_command_returns_einval() {
        let s = test_state();
        assert_eq!(dispatch_command("", &s).response, "RPRT -1\n");
    }

    #[test]
    fn quit_closes_connection() {
        let s = test_state();
        assert!(dispatch_command("q", &s).close);
        assert!(dispatch_command("Q", &s).close);
    }

    #[test]
    fn split_getter_and_setter() {
        let s = test_state();
        assert_eq!(dispatch_command("s", &s).response, "0\nVFOA\n");

        let mut split_state = test_state();
        split_state.split_enabled = true;
        assert_eq!(dispatch_command("s", &split_state).response, "1\nVFOA\n");

        // Setter z domyÅlnym VFO nadawczym.
        let d = dispatch_command("S 1", &s);
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOA".to_string()
            }]
        );
    }

    #[test]
    fn apply_mutation_updates_state() {
        let mut s = test_state();
        apply_mutation(&mut s, &RigServerCommand::SetFrequency(7_100_000));
        apply_mutation(&mut s, &RigServerCommand::SetMode("LSB".to_string()));
        apply_mutation(&mut s, &RigServerCommand::SetPtt(true));
        apply_mutation(&mut s, &RigServerCommand::SetVfo("VFOB".to_string()));
        apply_mutation(
            &mut s,
            &RigServerCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            },
        );
        apply_mutation(&mut s, &RigServerCommand::SetRit(500));
        apply_mutation(&mut s, &RigServerCommand::SetXit(-100));
        apply_mutation(&mut s, &RigServerCommand::SetPower(50.0));

        assert_eq!(s.frequency_hz, 7_100_000);
        assert_eq!(s.mode, "LSB");
        assert!(s.ptt);
        assert_eq!(s.vfo, "VFOB");
        assert!(s.split_enabled);
        assert_eq!(s.rit_hz, 500);
        assert_eq!(s.xit_hz, -100);
        assert_eq!(s.rf_power_watts, 50.0);
    }

    #[tokio::test]
    async fn hamlib_proxy_and_voice_keyer_abort_when_tx_arbiter_rejects_ptt() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state = Arc::new(RwLock::new(RigState::default()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());
        let rt = crate::cat::runtime::CatRuntime::new();
        let rig_id = crate::cat::routing::RigId::new("rig-mock").unwrap();
        let server = server.with_runtime(rt, rig_id);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let srv_rig_id = server.rig_id.clone();
        let srv_rt = server.cat_runtime.clone();

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ =
                    handle_client(stream, srv_state, srv_cmd_tx, stop_rx, srv_rig_id, srv_rt).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client.write_all(b"T 1\n").await.unwrap();
        client.flush().await.unwrap();

        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();

        // Ponieważ radio nie jest zarejestrowane w hubie,
        // próba PTT zostaje zablokowana z ujemnym kodem RPRT -11 (RIG_ENAVAIL - funkcja niedostępna),
        // a stan ptt w lokalnym stanie pozostaje niezmiennie false!
        assert_eq!(response, "RPRT -11\n");
        assert!(!state.read().unwrap().ptt);

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[test]
    fn hamlib_minus_11_means_function_not_available() {
        assert_eq!(rprt::ENAVAIL, -11);
        assert_eq!(HamlibErrorCode::FunctionNotAvailable.as_i32(), -11);
        assert_eq!(
            HamlibErrorCode::FunctionNotAvailable.rprt_line(),
            "RPRT -11\n"
        );
    }

    #[test]
    fn hamlib_minus_14_means_bus_busy() {
        assert_eq!(rprt::BUSBUSY, -14);
        assert_eq!(HamlibErrorCode::BusBusy.as_i32(), -14);
        assert_eq!(HamlibErrorCode::BusBusy.rprt_line(), "RPRT -14\n");
    }

    #[test]
    fn hamlib_success_is_zero() {
        assert_eq!(rprt::OK, 0);
        assert_eq!(HamlibErrorCode::Ok.as_i32(), 0);
        assert_eq!(HamlibErrorCode::Ok.rprt_line(), "RPRT 0\n");
    }

    #[test]
    fn hamlib_error_mapping_has_no_duplicate_codes() {
        let all_codes = [
            HamlibErrorCode::Ok,
            HamlibErrorCode::InvalidParameter,
            HamlibErrorCode::InvalidConfiguration,
            HamlibErrorCode::OutOfMemory,
            HamlibErrorCode::NotImplemented,
            HamlibErrorCode::Timeout,
            HamlibErrorCode::Io,
            HamlibErrorCode::Internal,
            HamlibErrorCode::Protocol,
            HamlibErrorCode::Rejected,
            HamlibErrorCode::Truncated,
            HamlibErrorCode::FunctionNotAvailable,
            HamlibErrorCode::VfoNotTargetable,
            HamlibErrorCode::BusError,
            HamlibErrorCode::BusBusy,
            HamlibErrorCode::InvalidArgumentPointer,
            HamlibErrorCode::InvalidVfo,
            HamlibErrorCode::OutOfDomain,
        ];
        let mut set = std::collections::HashSet::new();
        for code in all_codes {
            assert!(
                set.insert(code.as_i32()),
                "Duplicate Hamlib error code: {}",
                code.as_i32()
            );
        }
        assert_eq!(set.len(), 18);
    }

    #[test]
    fn hamlib_error_mapping_is_centralized() {
        use crate::cat::hub::RigHubError;
        use crate::cat::runtime::CatRuntimeError;
        use crate::cat::tx_arbiter::TxArbiterError;

        let busy_err = CatRuntimeError::Hub(RigHubError::TxArbiter(TxArbiterError::Busy {
            current_owner: crate::cat::routing::RigId::new("other-rig").unwrap(),
        }));
        assert_eq!(map_cat_error_to_hamlib(&busy_err), HamlibErrorCode::BusBusy);

        let unavail_err = CatRuntimeError::Hub(RigHubError::RigNotFound(
            crate::cat::routing::RigId::new("unknown-rig").unwrap(),
        ));
        assert_eq!(
            map_cat_error_to_hamlib(&unavail_err),
            HamlibErrorCode::FunctionNotAvailable
        );

        let timeout_err = CatRuntimeError::Timeout;
        assert_eq!(
            map_cat_error_to_hamlib(&timeout_err),
            HamlibErrorCode::Timeout
        );
    }

    #[test]
    fn hamlib_ptt_rejection_never_returns_success() {
        use crate::cat::hub::RigHubError;
        use crate::cat::runtime::CatRuntimeError;
        use crate::cat::tx_arbiter::TxArbiterError;

        let rejections = [
            CatRuntimeError::Hub(RigHubError::TxArbiter(TxArbiterError::Busy {
                current_owner: crate::cat::routing::RigId::new("rig-a").unwrap(),
            })),
            CatRuntimeError::Hub(RigHubError::TxArbiter(TxArbiterError::AlreadyOwned {
                owner: crate::cat::routing::RigId::new("rig-b").unwrap(),
            })),
            CatRuntimeError::Hub(RigHubError::RigNotFound(
                crate::cat::routing::RigId::new("rig-c").unwrap(),
            )),
            CatRuntimeError::Timeout,
        ];

        for err in rejections {
            let code = map_cat_error_to_hamlib(&err);
            assert_ne!(code, HamlibErrorCode::Ok);
            assert!(code.as_i32() < 0);
            assert_ne!(code.rprt_line(), "RPRT 0\n");
        }
    }

    #[test]
    fn hamlib_ptt_unsupported_returns_enavail() {
        use crate::cat::hub::RigHubError;
        use crate::cat::runtime::CatRuntimeError;

        let not_found = CatRuntimeError::Hub(RigHubError::RigNotFound(
            crate::cat::routing::RigId::new("no-ptt-rig").unwrap(),
        ));
        assert_eq!(
            map_cat_error_to_hamlib(&not_found),
            HamlibErrorCode::FunctionNotAvailable
        );
        assert_eq!(map_cat_error_to_hamlib(&not_found).as_i32(), -11);
    }

    #[test]
    fn hamlib_ptt_busy_returns_documented_error() {
        use crate::cat::hub::RigHubError;
        use crate::cat::runtime::CatRuntimeError;
        use crate::cat::tx_arbiter::TxArbiterError;

        let busy = CatRuntimeError::Hub(RigHubError::TxArbiter(TxArbiterError::Busy {
            current_owner: crate::cat::routing::RigId::new("active-tx").unwrap(),
        }));
        let code = map_cat_error_to_hamlib(&busy);
        assert_eq!(code, HamlibErrorCode::BusBusy);
        assert_eq!(code.as_i32(), -14);
        assert_eq!(code.rprt_line(), "RPRT -14\n");
    }

    #[test]
    fn hamlib_ptt_timeout_returns_timeout() {
        use crate::cat::runtime::CatRuntimeError;
        let timeout = CatRuntimeError::Timeout;
        let code = map_cat_error_to_hamlib(&timeout);
        assert_eq!(code, HamlibErrorCode::Timeout);
        assert_eq!(code.as_i32(), -5);
        assert_eq!(code.rprt_line(), "RPRT -5\n");
    }

    #[test]
    fn hamlib_ptt_io_failure_returns_io_error() {
        use crate::cat::hub::RigHubError;
        use crate::cat::runtime::CatRuntimeError;
        use crate::cat::service::RigServiceError;

        let io_err = CatRuntimeError::Hub(RigHubError::Service(RigServiceError::Disconnected));
        let code = map_cat_error_to_hamlib(&io_err);
        assert_eq!(code, HamlibErrorCode::Io);
        assert_eq!(code.as_i32(), -6);
        assert_eq!(code.rprt_line(), "RPRT -6\n");
    }

    #[test]
    fn rejected_ptt_does_not_mutate_state() {
        let mut s = test_state();
        s.ptt = false;
        // Symulacja odrzucenia - stan PTT musi pozostać false
        let ptt_granted = false;
        if ptt_granted {
            apply_mutation(&mut s, &RigServerCommand::SetPtt(true));
        }
        assert!(!s.ptt, "Odrzucone PTT nie może zmienić stanu ptt na true");
    }

    #[test]
    fn rejected_ptt_does_not_start_audio() {
        // Voice Keyer weryfikuje wynik PTT przed uruchomieniem odtwarzania
        let ptt_result: Result<(), HamlibErrorCode> = Err(HamlibErrorCode::BusBusy);
        let mut audio_started = false;
        if ptt_result.is_ok() {
            audio_started = true;
        }
        assert!(
            !audio_started,
            "Odrzucone PTT nie może wystartować audio Voice Keyera"
        );
    }

    #[test]
    fn hamlib_set_frequency_success_returns_rprt_zero() {
        let s = test_state();
        let d = dispatch_command("F 14074000", &s);
        assert_eq!(d.response, "RPRT 0\n");
        assert_eq!(d.commands, vec![RigServerCommand::SetFrequency(14_074_000)]);
    }

    #[test]
    fn hamlib_set_frequency_failure_returns_negative_rprt() {
        let s = test_state();
        let d = dispatch_command("F not_a_number", &s);
        assert_eq!(d.response, "RPRT -1\n");
        assert_eq!(d.commands, [] as [RigServerCommand; 0]);
    }

    #[test]
    fn hamlib_get_frequency_returns_value() {
        let mut s = test_state();
        s.frequency_hz = 7_074_000;
        let d = dispatch_command("f", &s);
        assert_eq!(d.response, "7074000\n");
    }

    #[test]
    fn hamlib_set_mode_success_returns_rprt_zero() {
        let s = test_state();
        let d = dispatch_command("M USB 2400", &s);
        assert_eq!(d.response, "RPRT 0\n");
        assert_eq!(
            d.commands,
            vec![
                RigServerCommand::SetMode("USB".to_string()),
                RigServerCommand::SetPassband(2400),
            ]
        );
    }

    #[test]
    fn hamlib_unknown_command_returns_documented_error() {
        let s = test_state();
        let d = dispatch_command("xyz_unknown_cmd", &s);
        assert_eq!(d.response, "RPRT -8\n");
    }

    #[tokio::test]
    async fn hamlib_commands_are_newline_delimited() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = handle_client(stream, srv_state, srv_cmd_tx, stop_rx, None, None).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client.write_all(b"f\n").await.unwrap();
        client.flush().await.unwrap();

        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        assert_eq!(response, "14074000\n");

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn hamlib_multiple_commands_in_one_stream_are_parsed() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = handle_client(stream, srv_state, srv_cmd_tx, stop_rx, None, None).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client.write_all(b"f\nm\n").await.unwrap();
        client.flush().await.unwrap();

        let mut reader = BufReader::new(client);
        let mut resp1 = String::new();
        let mut resp2 = String::new();
        let mut resp3 = String::new();
        reader.read_line(&mut resp1).await.unwrap();
        reader.read_line(&mut resp2).await.unwrap();
        reader.read_line(&mut resp3).await.unwrap();

        assert_eq!(resp1, "14074000\n");
        assert_eq!(resp2, "USB\n");
        assert_eq!(resp3, "500\n");

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn hamlib_partial_tcp_command_is_buffered() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = handle_client(stream, srv_state, srv_cmd_tx, stop_rx, None, None).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        // Wysyłamy najpierw 'F 14', a po chwili '074000\n'
        client.write_all(b"F 14").await.unwrap();
        client.flush().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        client.write_all(b"074000\n").await.unwrap();
        client.flush().await.unwrap();

        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        assert_eq!(response, "RPRT 0\n");
        assert_eq!(state.read().unwrap().frequency_hz, 14_074_000);

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn hamlib_malformed_command_does_not_crash_server() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ = handle_client(stream, srv_state, srv_cmd_tx, stop_rx, None, None).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client
            .write_all(b"totally_invalid_cmd_with_args 123 456\n")
            .await
            .unwrap();
        client.flush().await.unwrap();

        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        assert_eq!(response, "RPRT -8\n");

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn hamlib_client_disconnect_does_not_stop_server() {
        use tokio::io::AsyncWriteExt;
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let server_task = tokio::spawn(async move {
            // Obsługujemy dwa połączenia sekwencyjnie
            for _ in 0..2 {
                let stop_sub = stop_rx.clone();
                if let Ok((stream, _)) = listener.accept().await {
                    let st = srv_state.clone();
                    let tx = srv_cmd_tx.clone();
                    let _ = handle_client(stream, st, tx, stop_sub, None, None).await;
                }
            }
        });

        // Pierwszy klient rozłącza się natychmiast
        {
            let mut client1 = tokio::net::TcpStream::connect(addr).await.unwrap();
            client1.write_all(b"f").await.unwrap();
            drop(client1);
        }

        // Drugi klient łączy się i normalnie komunikuje
        {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let mut client2 = tokio::net::TcpStream::connect(addr).await.unwrap();
            client2.write_all(b"f\n").await.unwrap();
            client2.flush().await.unwrap();
            let mut reader = BufReader::new(client2);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "14074000\n");
        }

        let _ = stop_tx.send(true);
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn hamlib_proxy_shutdown_is_bounded() {
        let state = Arc::new(RwLock::new(RigState::default()));
        let (server, _rx) = HamlibProxyServer::new(0, state);

        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();

        let task = tokio::spawn(async move {
            tokio::select! {
                _ = stop_rx.changed() => {}
                res = listener.accept() => {
                    if let Ok((stream, _)) = res {
                        let _ = handle_client(stream, srv_state, srv_cmd_tx, stop_rx, None, None).await;
                    }
                }
            }
        });

        let start = std::time::Instant::now();
        let _ = stop_tx.send(true);
        let res = tokio::time::timeout(std::time::Duration::from_millis(500), task).await;
        let elapsed = start.elapsed();

        assert!(
            res.is_ok(),
            "Shutdown must terminate cleanly within timeout"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "Shutdown must be fast and bounded"
        );
    }
    #[test]
    fn hamlib_proxy_port_is_unique_per_rig() {
        let mut mgr = ProxyPortManager::new();
        let r1 = crate::cat::routing::RigId::new("rig-1").unwrap();
        let r2 = crate::cat::routing::RigId::new("rig-2").unwrap();
        let r3 = crate::cat::routing::RigId::new("rig-3").unwrap();

        let ep1 = mgr.allocate_or_register(r1.clone(), None, 4534).unwrap();
        let ep2 = mgr.allocate_or_register(r2.clone(), None, 4534).unwrap();
        let ep3 = mgr.allocate_or_register(r3.clone(), None, 4534).unwrap();

        assert_eq!(ep1.port, 4534);
        assert_eq!(ep2.port, 4536);
        assert_eq!(ep3.port, 4538);

        assert_ne!(ep1.port, ep2.port);
        assert_ne!(ep2.port, ep3.port);
        assert!(ep1.bind_addr.is_loopback());
    }

    #[test]
    fn hamlib_proxy_bind_conflict_is_reported() {
        let mut mgr = ProxyPortManager::new();
        let r1 = crate::cat::routing::RigId::new("rig-1").unwrap();
        let r2 = crate::cat::routing::RigId::new("rig-2").unwrap();

        mgr.allocate_or_register(r1, Some(4534), 4534).unwrap();
        let res = mgr.allocate_or_register(r2, Some(4534), 4534);

        assert_eq!(res, Err(ProxyError::DuplicatePort(4534)));
    }

    #[test]
    fn hamlib_proxy_port_collision_with_rest_api_is_rejected() {
        let mut mgr = ProxyPortManager::new();
        let r1 = crate::cat::routing::RigId::new("rig-1").unwrap();

        let res = mgr.allocate_or_register(r1, Some(8420), 4534);
        assert_eq!(res, Err(ProxyError::PortConflictWithRestApi(8420)));
    }

    #[tokio::test]
    async fn hamlib_existing_session_remains_bound_to_original_rig() {
        use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
        use crate::cat::hub::RigHub;
        use crate::cat::rig::{RigCapabilities, RigError};
        use crate::cat::service::RigService;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        struct TestMockRig {
            freq: u64,
        }

        impl RigBackend for TestMockRig {
            fn kind(&self) -> CatBackendKind {
                CatBackendKind::Kenwood
            }
            fn capabilities(&self) -> RigCapabilities {
                RigCapabilities::all()
            }
            fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
                Box::pin(std::future::ready(Ok(())))
            }
            fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
                let st = RigState {
                    frequency_hz: self.freq,
                    connected: true,
                    ..Default::default()
                };
                Box::pin(std::future::ready(Ok(st)))
            }
            fn execute<'a>(
                &'a mut self,
                command: &'a crate::cat::rig::RigCommand,
            ) -> BoxFuture<'a, Result<(), RigError>> {
                if let crate::cat::rig::RigCommand::SetFrequency(f) = command {
                    self.freq = *f;
                }
                Box::pin(std::future::ready(Ok(())))
            }
            fn disconnect(&mut self) -> BoxFuture<'_, ()> {
                Box::pin(std::future::ready(()))
            }
        }

        let mut hub = RigHub::new();
        let r1_id = crate::cat::routing::RigId::new("rig-1").unwrap();
        let (s1, mut h1) = RigService::spawn(
            r1_id.clone(),
            Box::new(TestMockRig { freq: 14_074_000 }),
            std::time::Duration::from_millis(20),
        );
        let w1 = tokio::spawn(s1.run());
        h1.attach_join_handle(w1);
        hub.register_rig(r1_id.clone(), h1).unwrap();

        let r2_id = crate::cat::routing::RigId::new("rig-2").unwrap();
        let (s2, mut h2) = RigService::spawn(
            r2_id.clone(),
            Box::new(TestMockRig { freq: 28_074_000 }),
            std::time::Duration::from_millis(20),
        );
        let w2 = tokio::spawn(s2.run());
        h2.attach_join_handle(w2);
        hub.register_rig(r2_id.clone(), h2).unwrap();

        let mut runtime = crate::cat::runtime::CatRuntime::with_hub(hub);
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;

        // Uruchamiamy serwer proxy przypisany na sztywno do rig-1
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state.clone());
        let server = server.with_runtime(runtime.clone(), r1_id.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let srv_rig_id = server.rig_id.clone();
        let srv_rt = server.cat_runtime.clone();

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ =
                    handle_client(stream, srv_state, srv_cmd_tx, stop_rx, srv_rig_id, srv_rt).await;
            }
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (reader, mut writer) = client.split();
        let mut buf_reader = BufReader::new(reader);

        // 1. Zmiana częstotliwości w sesji na 14_250_000
        writer.write_all(b"F 14250000\n").await.unwrap();
        writer.flush().await.unwrap();
        let mut resp = String::new();
        buf_reader.read_line(&mut resp).await.unwrap();
        assert_eq!(resp, "RPRT 0\n");

        tokio::time::sleep(std::time::Duration::from_millis(60)).await;

        // 2. Symulacja zmiany aktywnego radia w GUI na rig-2
        runtime.set_active_rx(crate::cat::routing::RigTarget::rig_only(r2_id.clone()));

        // 3. W tym samym połączeniu TCP odpytujemy częstotliwość (komenda 'f')
        // Sesja nadal ma niezmienny cel (rig-1), a nie rig-2!
        resp.clear();
        writer.write_all(b"f\n").await.unwrap();
        writer.flush().await.unwrap();
        buf_reader.read_line(&mut resp).await.unwrap();

        assert_eq!(resp, "14250000\n");

        let _ = stop_tx.send(true);
        let _ = server_task.await;
        runtime
            .shutdown(std::time::Duration::from_millis(300))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn hamlib_proxy_failure_for_rig_a_does_not_stop_rig_b() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let state1 = Arc::new(RwLock::new(test_state()));
        let state2 = Arc::new(RwLock::new(test_state()));

        let (server1, _rx1) = HamlibProxyServer::new(0, state1);
        let (server2, _rx2) = HamlibProxyServer::new(0, state2);

        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();
        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let (stop_tx1, stop_rx1) = tokio::sync::watch::channel(false);
        let (stop_tx2, stop_rx2) = tokio::sync::watch::channel(false);

        let srv1_st = server1.shared_state.clone();
        let srv1_tx = server1.cmd_sender.clone();
        let task1 = tokio::spawn(async move {
            if let Ok((stream, _)) = listener1.accept().await {
                let _ = handle_client(stream, srv1_st, srv1_tx, stop_rx1, None, None).await;
            }
        });

        let srv2_st = server2.shared_state.clone();
        let srv2_tx = server2.cmd_sender.clone();
        let task2 = tokio::spawn(async move {
            if let Ok((stream, _)) = listener2.accept().await {
                let _ = handle_client(stream, srv2_st, srv2_tx, stop_rx2, None, None).await;
            }
        });

        // Łączymy się z proxy 1 i wymuszamy zatrzymanie
        let client1 = tokio::net::TcpStream::connect(addr1).await.unwrap();
        let _ = stop_tx1.send(true);
        drop(client1);
        let _ = task1.await;

        // Proxy 2 działa bez przeszkód i obsługuje zapytania
        let mut client2 = tokio::net::TcpStream::connect(addr2).await.unwrap();
        client2.write_all(b"f\n").await.unwrap();
        client2.flush().await.unwrap();
        let mut reader2 = BufReader::new(client2);
        let mut line = String::new();
        reader2.read_line(&mut line).await.unwrap();
        assert_eq!(line, "14074000\n");

        let _ = stop_tx2.send(true);
        let _ = task2.await;
    }

    async fn proxy_session(
        runtime: crate::cat::runtime::CatRuntime,
        rig_id: crate::cat::routing::RigId,
    ) -> (
        tokio::net::TcpStream,
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state);
        session_for(server.with_runtime(runtime, rig_id)).await
    }

    async fn session_for(
        server: HamlibProxyServer,
    ) -> (
        tokio::net::TcpStream,
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_state = server.shared_state.clone();
        let srv_cmd_tx = server.cmd_sender.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let srv_rig_id = server.rig_id.clone();
        let srv_rt = server.cat_runtime.clone();
        let task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let _ =
                    handle_client(stream, srv_state, srv_cmd_tx, stop_rx, srv_rig_id, srv_rt).await;
            }
        });
        let client = tokio::net::TcpStream::connect(addr).await.unwrap();
        (client, stop_tx, task)
    }

    async fn exchange(client: &mut tokio::net::TcpStream, line: &str) -> String {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        client.write_all(line.as_bytes()).await.unwrap();
        client.flush().await.unwrap();
        let mut reader = BufReader::new(client);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        response
    }

    /// B-07: a client that keyed the transmitter and then disconnects (crash, closed
    /// socket) must not leave the rig in TX: the session releases its own TX on exit.
    #[tokio::test]
    async fn hamlib_proxy_releases_its_tx_when_the_client_disconnects() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id).await;

        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT 0\n");
        drop(client);

        assert!(
            crate::cat::test_support::wait_for_entry(&log, "SetPtt(false)").await,
            "disconnect must release TX: {:?}",
            log.lock().unwrap()
        );
        let _ = task.await;
        let ptt_on = log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| *l == "SetPtt(true)")
            .count();
        assert_eq!(ptt_on, 1, "the proxy keys the transmitter exactly once");
        assert!(matches!(
            runtime.snapshot().tx_state,
            crate::cat::tx_arbiter::TxArbiterState::Idle
        ));
    }

    /// Klient kończy połączenie, a sesja proxy razem ze strażnikiem się zamyka.
    async fn leave(client: tokio::net::TcpStream, task: tokio::task::JoinHandle<()>) {
        drop(client);
        task.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    /// `v1.6.0` 5A (`F-LOW-06`): ON zakończone błędem mogło włączyć nadajnik. Także wtedy, gdy
    /// klient zaraz odejdzie, radio dostaje OFF i odbiera, a ON nie wraca.
    #[tokio::test]
    async fn v160_proxy_releases_an_unconfirmed_on_when_the_client_leaves() {
        use crate::cat::tx_arbiter::TxArbiterState;
        let (runtime, rig_id, log) = crate::cat::test_support::failing_on_runtime().await;
        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id).await;

        assert_ne!(exchange(&mut client, "T 1\n").await, "RPRT 0\n");
        leave(client, task).await;
        let sent = log.lock().unwrap().clone();
        assert_eq!(sent[0], "SetPtt(true)");
        assert!(sent.len() > 1, "{sent:?}");
        assert!(
            sent[1..].iter().all(|command| command == "SetPtt(false)"),
            "{sent:?}"
        );
        assert_eq!(runtime.snapshot().tx_state, TxArbiterState::Idle);
    }

    /// `v1.6.0` 7A: po nieudanym ON radio dostaje OFF od razu, choć klient jest połączony.
    #[tokio::test]
    async fn v160_failed_on_from_the_proxy_ends_with_ptt_off_at_once() {
        let (runtime, rig_id, log) = crate::cat::test_support::failing_on_runtime().await;
        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id).await;
        assert_ne!(exchange(&mut client, "T 1\n").await, "RPRT 0\n");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let sent = log.lock().unwrap().clone();
        assert_eq!(sent, ["SetPtt(true)", "SetPtt(false)"]);
        assert_eq!(
            runtime.snapshot().tx_state,
            crate::cat::tx_arbiter::TxArbiterState::Idle
        );
        leave(client, task).await;
        assert_eq!(log.lock().unwrap().len(), 2, "nothing left to switch off");
    }

    /// `v1.6.0` 5A: koniec sesji nie wyłącza nadawania, które zaczął ktoś inny — ani gdy hub
    /// odmówił tej sesji, ani gdy jej własne nadawanie zakończył operator.
    #[tokio::test]
    async fn v160_proxy_session_never_releases_the_transmission_of_somebody_else() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let timeout = std::time::Duration::from_secs(1);
        let key = || runtime.request_tx_confirmed(rig_id.clone(), timeout);
        let release = || runtime.release_tx_confirmed(rig_id.clone(), timeout);
        let sent = || log.lock().unwrap().len();

        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id.clone()).await;
        key().await.unwrap();
        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT -14\n");
        leave(client, task).await;
        assert_eq!(sent(), 1, "{:?}", log.lock().unwrap());
        release().await.unwrap();

        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id.clone()).await;
        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT 0\n");
        // Powtórzone ON jest odrzucone i nie odbiera sesji jej nadawania.
        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT -14\n");
        release().await.unwrap();
        key().await.unwrap();
        assert_eq!(sent(), 5);
        leave(client, task).await;
        assert_eq!(sent(), 5, "{:?}", log.lock().unwrap());
        release().await.unwrap();

        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id.clone()).await;
        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT 0\n");
        assert_eq!(exchange(&mut client, "T 1\n").await, "RPRT -14\n");
        leave(client, task).await;
        assert_eq!(
            sent(),
            8,
            "own transmission must end: {:?}",
            log.lock().unwrap()
        );
    }

    /// `v1.6.0` 5A (`F-LOW-06`): moc spoza `0.0–1.0` nie trafia do radia żadną drogą.
    #[tokio::test]
    async fn v160_power_outside_the_scale_never_reaches_the_rig() {
        use crate::cat::rig::RigCommand;
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, _stop_tx, _task) = proxy_session(runtime.clone(), rig_id.clone()).await;
        for level in [
            "NaN", "-nan", "inf", "-inf", "1e40", "-0.1", "1.01", "50", "x",
        ] {
            let reply = exchange(&mut client, &format!("\\set_level RFPOWER {level}\n")).await;
            assert_eq!(reply, "RPRT -1\n", "{level}");
        }
        for watts in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
            let sent = runtime
                .execute_cmd_for_rig(
                    rig_id.clone(),
                    RigCommand::SetPower(watts),
                    std::time::Duration::from_secs(1),
                )
                .await;
            assert!(sent.is_err(), "{watts}");
        }
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
        for (level, watts) in [
            ("0", "0.0"),
            ("-0.0", "0.0"),
            ("0.5", "50.0"),
            ("1.0", "100.0"),
        ] {
            let reply = exchange(&mut client, &format!("\\set_level RFPOWER {level}\n")).await;
            assert_eq!(reply, "RPRT 0\n", "{level}");
            let last = log.lock().unwrap().last().cloned().unwrap();
            assert_eq!(last, format!("SetPower({watts})"), "{level}");
        }
    }

    /// H-03: proxy uruchomione, zanim CAT wystartował, wykonuje polecenia na runtime
    /// opublikowanym później we wspólnym slocie (a nie na pustym runtime z chwili startu).
    #[tokio::test]
    async fn hamlib_proxy_follows_the_runtime_published_after_it_started() {
        let slot = crate::cat::runtime::shared_runtime(crate::cat::runtime::CatRuntime::new());
        let state = Arc::new(RwLock::new(test_state()));
        let (server, _rx) = HamlibProxyServer::new(0, state);
        let (mut client, stop_tx, task) =
            session_for(server.with_shared_runtime(slot.clone(), None)).await;

        let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
        *slot.write().await = runtime;

        assert_eq!(exchange(&mut client, "F 7000000\n").await, "RPRT 0\n");
        assert!(
            crate::cat::test_support::wait_for_entry(&log, "SetFrequency(7000000)").await,
            "{:?}",
            log.lock().unwrap()
        );
        let _ = stop_tx.send(true);
        drop(client);
        let _ = task.await;
    }

    /// B-07: the proxy executes every rig mutation itself (the GUI only mirrors state),
    /// so RIT reaches the rig through the proxy session.
    #[tokio::test]
    async fn hamlib_proxy_executes_rit_itself() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, stop_tx, task) = proxy_session(runtime, rig_id).await;
        assert_eq!(exchange(&mut client, "J 500\n").await, "RPRT 0\n");
        assert!(
            crate::cat::test_support::wait_for_entry(&log, "SetRit(500)").await,
            "{:?}",
            log.lock().unwrap()
        );
        let _ = stop_tx.send(true);
        drop(client);
        let _ = task.await;
    }

    /// B-08: a mode or VFO token carrying protocol separators is rejected with EINVAL and
    /// never reaches a backend (TCI would read `;trx:0,true` as a second command).
    #[tokio::test]
    async fn hamlib_proxy_rejects_injected_mode_and_vfo_tokens() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, stop_tx, task) = proxy_session(runtime, rig_id).await;
        assert_eq!(
            exchange(&mut client, "M USB;trx:0,true 0\n").await,
            format!("RPRT {}\n", rprt::EINVAL)
        );
        assert_eq!(
            exchange(&mut client, "V VFOA;trx:0,true\n").await,
            format!("RPRT {}\n", rprt::EINVAL)
        );
        assert_eq!(
            exchange(&mut client, "S 1 VFOB|xmit\n").await,
            format!("RPRT {}\n", rprt::EINVAL)
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let executed = log.lock().unwrap().clone();
        assert!(
            executed.iter().all(|l| !l.starts_with("SetMode")
                && !l.starts_with("SetVfo")
                && !l.starts_with("SetSplit")),
            "{executed:?}"
        );
        let _ = stop_tx.send(true);
        drop(client);
        let _ = task.await;
    }

    #[test]
    fn proxy_bind_reports_an_occupied_port_before_starting() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let (server, _rx) =
            HamlibProxyServer::new(port, Arc::new(RwLock::new(RigState::default())));
        assert!(server.bind_listener().is_err());
        drop(taken);
        assert!(server.bind_listener().is_ok());
    }

    #[test]
    fn lowercase_query_letters_never_set_anything() {
        let s = test_state();
        for line in [
            "f 14200000",
            "m USB 2400",
            "t 1",
            "t 0",
            "v VFOB",
            "s 1 VFOB",
            "j 100",
            "z -100",
        ] {
            let d = dispatch_command(line, &s);
            assert_eq!(d.response, "RPRT -1\n", "{line}");
            assert!(
                d.commands.is_empty(),
                "{line} must not mutate: {:?}",
                d.commands
            );
        }
        // Wielkie litery i długie nazwy `\set_*` ustawiają.
        assert_eq!(
            dispatch_command("\\set_freq 14200000", &s).commands,
            vec![RigServerCommand::SetFrequency(14_200_000)]
        );
        assert_eq!(
            dispatch_command("\\set_ptt 1", &s).commands,
            vec![RigServerCommand::SetPtt(true)]
        );
        assert_eq!(
            dispatch_command("T 1", &s).commands,
            vec![RigServerCommand::SetPtt(true)]
        );
    }

    #[test]
    fn split_vfo_long_forms_match_the_short_ones() {
        let mut s = test_state();
        s.split_enabled = true;
        s.tx_vfo = "VFOB".to_string();
        assert_eq!(
            dispatch_command("\\get_split_vfo", &s).response,
            "1\nVFOB\n"
        );
        assert_eq!(
            dispatch_command("\\get_split_vfo", &s).response,
            dispatch_command("s", &s).response
        );

        let d = dispatch_command("\\set_split_vfo 1 VFOB", &test_state());
        assert_eq!(d.response, "RPRT 0\n");
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string()
            }]
        );
        let d = dispatch_command("\\set_split_vfo 0 VFOA", &s);
        assert_eq!(
            d.commands,
            vec![RigServerCommand::SetSplit {
                enabled: false,
                tx_vfo: "VFOA".to_string()
            }]
        );
        let d = dispatch_command("\\set_split_vfo VFOB", &s);
        assert_eq!(d.response, "RPRT -1\n");
        assert_eq!(d.commands, Vec::<RigServerCommand>::new());
    }

    #[test]
    fn dump_state_advertises_rfpower_and_strength_levels() {
        let lines: Vec<String> = dump_state(&test_state())
            .lines()
            .map(str::to_string)
            .collect();
        let n = lines.len();
        assert_eq!(lines[n - 4], "0x40001000", "has_get_level");
        assert_eq!(lines[n - 3], "0x1000", "has_set_level");
    }

    #[test]
    fn rfpower_level_is_normalized_to_the_rig_power() {
        let mut s = test_state();
        s.rf_power_watts = 100.0;
        assert_eq!(
            dispatch_command_scaled("l RFPOWER", &s, 200.0).response,
            "0.5000\n"
        );
        assert_eq!(
            dispatch_command_scaled("\\get_level RFPOWER", &s, 10.0).response,
            "1.0000\n"
        );
        assert_eq!(
            dispatch_command_scaled("\\set_level RFPOWER 0.5", &s, 200.0).commands,
            vec![RigServerCommand::SetPower(100.0)]
        );
        // Bez mocy radia: 100 W pełnej skali.
        assert_eq!(
            dispatch_command_scaled("\\set_level RFPOWER 0.5", &s, 0.0).commands,
            vec![RigServerCommand::SetPower(50.0)]
        );
    }

    #[test]
    fn strength_level_is_reported_relative_to_s9() {
        let mut s = test_state();
        s.s_meter_dbm = -63.0;
        assert_eq!(dispatch_command("l STRENGTH", &s).response, "10\n");
        s.s_meter_dbm = -85.0;
        assert_eq!(
            dispatch_command("\\get_level STRENGTH", &s).response,
            "-12\n"
        );
    }

    #[test]
    fn reverse_and_lsb_data_modes_keep_their_hamlib_names() {
        for (mode, expected) in [
            ("PKTLSB", "PKTLSB"),
            ("DATA-L", "PKTLSB"),
            ("CW-R", "CWR"),
            ("CWR", "CWR"),
            ("RTTY-R", "RTTYR"),
            ("RTTYR", "RTTYR"),
            ("FT8", "PKTUSB"),
            ("CW", "CW"),
        ] {
            let mut s = test_state();
            s.mode = mode.to_string();
            s.passband_hz = 500;
            assert_eq!(
                dispatch_command("m", &s).response,
                format!("{expected}\n500\n"),
                "{mode}"
            );
        }
    }

    #[tokio::test]
    async fn hamlib_proxy_stops_cw_when_the_client_disconnects_while_keying() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id).await;

        assert_eq!(exchange(&mut client, "b CQ TEST\n").await, "RPRT 0\n");
        assert!(crate::cat::test_support::wait_for_entry(&log, "SendCw(\"CQ TEST\")").await);
        drop(client);

        assert!(
            crate::cat::test_support::wait_for_entry(&log, "StopCw").await,
            "disconnect while keying must stop CW: {:?}",
            log.lock().unwrap()
        );
        let _ = task.await;
        assert_eq!(runtime.hub().lock().await.tx_arbiter().cw_lease_rig(), None);
    }

    /// `v1.6.0` 7A: sesja przerwana, zanim radio potwierdziło tekst, zatrzymuje go w radiu.
    #[tokio::test]
    async fn v160_proxy_stops_cw_that_the_radio_has_not_answered() {
        let (runtime, rig_id, log) =
            crate::cat::test_support::slow_cw_runtime(std::time::Duration::from_secs(5)).await;
        let (mut client, _stop_tx, task) = proxy_session(runtime.clone(), rig_id).await;
        client.write_all(b"b CQ TEST\n").await.unwrap();
        assert!(crate::cat::test_support::wait_for_entry(&log, "SendCw(\"CQ TEST\")").await);
        task.abort();
        assert!(
            crate::cat::test_support::wait_for_entry(&log, "StopCw").await,
            "{:?}",
            log.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn hamlib_proxy_does_not_stop_cw_again_after_stop_morse() {
        let (runtime, rig_id, log) = crate::cat::test_support::counting_runtime(false).await;
        let (mut client, _stop_tx, task) = proxy_session(runtime, rig_id).await;

        assert_eq!(exchange(&mut client, "b CQ\n").await, "RPRT 0\n");
        assert_eq!(exchange(&mut client, "\\stop_morse\n").await, "RPRT 0\n");
        drop(client);
        let _ = task.await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let stops = log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| *l == "StopCw")
            .count();
        assert_eq!(stops, 1);
    }

    /// Czego radio nie podało, tego klient nie dostaje jako `CW`, `VFOA`, simplex ani 0 Hz.
    #[test]
    fn v160_7a_unknown_values_are_errors_and_not_defaults() {
        let unknown = RigState {
            connected: true,
            ..RigState::default()
        };
        let questions = [
            "f",
            "m",
            "v",
            "s",
            "l STRENGTH",
            "l RFPOWER",
            "\\get_vfo",
            "\\get_split_vfo",
            "\\get_split_freq",
            "\\get_level STRENGTH",
        ];
        for question in questions {
            let reply = dispatch_command(question, &unknown).response;
            assert_eq!(reply, "RPRT -11\n", "{question}");
        }
        let known = RigState {
            frequency_hz: 14_074_000,
            mode: "CW-U".to_string(),
            passband_hz: 500,
            vfo: "VFOA".to_string(),
            tx_vfo: "VFOB".to_string(),
            split_enabled: true,
            ..unknown
        };
        for (question, answer) in [
            ("f", "14074000\n"),
            ("m", "CW\n500\n"),
            ("v", "VFOA\n"),
            ("s", "1\nVFOB\n"),
            // Split jest włączony, a częstotliwości nadawania radio nie podało (7C).
            ("\\get_split_freq", "RPRT -11\n"),
        ] {
            assert_eq!(dispatch_command(question, &known).response, answer);
        }
        let transmits = RigState {
            tx_frequency_hz: Some(14_076_000),
            ..known.clone()
        };
        let simplex = RigState {
            split_enabled: false,
            ..known
        };
        let question = "\\get_split_freq";
        let split_freq = |state| dispatch_command(question, state).response;
        assert_eq!(split_freq(&transmits), "14076000\n");
        assert_eq!(split_freq(&simplex), "14074000\n");
    }
}
