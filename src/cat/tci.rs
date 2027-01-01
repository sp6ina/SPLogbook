// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Transceiver Control Interface (TCI) Protocol (ExpertSDR / SunSDR / Thetis).
//!
//! Formalna specyfikacja TCI:
//! Dokument: "TCI Protocol.pdf" (ExpertSDR3 / TCI v1.x z oficjalnego repozytorium ExpertSDR3/TCI).
//! Sekcje specyfikacji zaimplementowane w niniejszym module:
//! - "Connection" / "Ready": Handshake WebSocket ws://<host>:<port> kończony instrukcją `ready;`
//! - "VFO": format `vfo:RECEIVER,VFO,FREQUENCY;` (częstotliwości VFO A i VFO B w Hz)
//! - "MODULATION": format `modulation:RECEIVER,MODE;` (mapowanie emisji SDR na nazwy domenowe)
//! - "TRX": format `trx:RECEIVER,STATE;` (sterowanie PTT nadawanie/odbiór)
//! - "SPLIT_ENABLE": format `split_enable:RECEIVER,STATE;` (tryb pracy Split)
//! - "RIT_ENABLE": format `rit_enable:RECEIVER,STATE;` (włączenie/wyłączenie RIT)
//! - "RIT_OFFSET": format `rit_offset:RECEIVER,OFFSET;` (przesunięcie częstotliwości RIT w Hz)
//! - "XIT_ENABLE": format `xit_enable:RECEIVER,STATE;` (włączenie/wyłączenie XIT)
//! - "XIT_OFFSET": format `xit_offset:RECEIVER,OFFSET;` (przesunięcie częstotliwości XIT w Hz)
//! - "DRIVE": format `drive:RECEIVER,VALUE;` (poziom mocy RF 0-100%)
//! - "SPOT": format `spot:CALLSIGN,FREQ,COLOR,TEXT;` (naniesienie spotu DX na wodospad)
//! - "CW_MACROS": format `cw_macros:TRX,TEXT;` (nadawanie tekstu CW; TCI 1.6: `:` → `^`,
//!   `,` → `~`, `;` → `*` w tekście), prędkość osobno: `cw_macros_speed:WPM;`

use crate::cat::frame_log::{FrameDirection, FrameEncoding, FrameTap};
use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState, VfoPair, vfo_choice};

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Komunikat protokołu TCI (powiadomienie serwera lub zdekodowane polecenie).
#[derive(Debug, Clone, PartialEq)]
pub enum TciMessage {
    /// Sygnał zakończenia bloku inicjalizacyjnego (`ready;`).
    Ready,
    /// Aktualizacja częstotliwości VFO (`vfo:receiver,vfo,freq_hz;`).
    Vfo { receiver: u8, vfo: u8, freq_hz: u64 },
    /// Zmiana modulacji (`modulation:receiver,mode;`).
    Modulation { receiver: u8, mode: String },
    /// Stan nadawania PTT (`trx:receiver,transmitting;`).
    Trx { receiver: u8, transmitting: bool },
    /// Stan trybu Split (`split_enable:receiver,enabled;`).
    SplitEnable { receiver: u8, enabled: bool },
    /// Włączenie/wyłączenie RIT (`rit_enable:receiver,enabled;`).
    RitEnable { receiver: u8, enabled: bool },
    /// Przesunięcie RIT w Hz (`rit_offset:receiver,offset_hz;`).
    RitOffset { receiver: u8, offset_hz: i32 },
    /// Włączenie/wyłączenie XIT (`xit_enable:receiver,enabled;`).
    XitEnable { receiver: u8, enabled: bool },
    /// Przesunięcie XIT w Hz (`xit_offset:receiver,offset_hz;`).
    XitOffset { receiver: u8, offset_hz: i32 },
    /// Poziom wysterowania / mocy RF w procentach (`drive:receiver,value;`).
    Drive { receiver: u8, value: u32 },
    /// Spot DX na wodospadzie SDR (TCI 2.1: `spot:callsign,mode,frequency,ARGB,text;`).
    Spot {
        callsign: String,
        mode: String,
        freq_hz: u64,
        color: u32,
        text: String,
    },
    /// Makro CW (`cw_macros:trx,text;`), tekst po zdjęciu zastępników znaków.
    CwMacro { trx: u8, text: String },
    /// Nieznana lub niewspierana instrukcja TCI.
    Unknown(String),
}

fn escape_cw_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            ':' => '^',
            ',' => '~',
            ';' => '*',
            other => other,
        })
        .collect()
}

fn unescape_cw_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '^' => ':',
            '~' => ',',
            '*' => ';',
            other => other,
        })
        .collect()
}

/// Kodek protokołu TCI: podział ramki tekstowej, parsowanie i formatowanie poleceń.
pub struct TciCodec;

/// Alias wstecznej zgodności dla istniejącego API.
pub type TciProtocol = TciCodec;

impl TciCodec {
    /// Formatuje polecenie ustawienia VFO (częstotliwości w Hz).
    pub fn cmd_set_vfo(receiver: u8, vfo: u8, freq_hz: u64) -> String {
        format!("vfo:{receiver},{vfo},{freq_hz};")
    }

    /// Formatuje polecenie zmiany modulacji (USB, LSB, CW, DIGU, etc.).
    pub fn cmd_set_mode(receiver: u8, mode: &str) -> String {
        let tci_mode = Self::mode_to_tci(mode);
        format!("modulation:{receiver},{tci_mode};")
    }

    /// Formatuje polecenie PTT (nadawanie / odbiór).
    pub fn cmd_set_trx(receiver: u8, enable_tx: bool) -> String {
        format!("trx:{receiver},{enable_tx};")
    }

    /// Formatuje polecenie włączenia/wyłączenia trybu Split.
    pub fn cmd_set_split(receiver: u8, enable: bool) -> String {
        format!("split_enable:{receiver},{enable};")
    }

    /// Formatuje polecenie RIT (włączenie + przesunięcie).
    pub fn cmd_set_rit(receiver: u8, enable: bool, offset_hz: i32) -> String {
        if enable {
            format!("rit_enable:{receiver},true;rit_offset:{receiver},{offset_hz};")
        } else {
            format!("rit_enable:{receiver},false;rit_offset:{receiver},0;")
        }
    }

    /// Formatuje polecenie XIT (włączenie + przesunięcie).
    pub fn cmd_set_xit(receiver: u8, enable: bool, offset_hz: i32) -> String {
        if enable {
            format!("xit_enable:{receiver},true;xit_offset:{receiver},{offset_hz};")
        } else {
            format!("xit_enable:{receiver},false;xit_offset:{receiver},0;")
        }
    }

    /// Formatuje polecenie wysterowania mocy RF (0-100).
    pub fn cmd_set_drive(receiver: u8, value: u32) -> String {
        format!("drive:{receiver},{value};")
    }

    /// Spot DX na panoramie (TCI 1.6: `SPOT:callsign,mode,frequency,ARGB,text;`).
    /// Separatory protokołu (`:`, `,`, `;`) w polach tekstowych są zastępowane spacją.
    pub fn cmd_add_spot(spot: &crate::cat::rig::PanadapterSpot) -> String {
        let clean = |text: &str| -> String {
            text.chars()
                .map(|c| {
                    if matches!(c, ':' | ',' | ';') || c.is_control() {
                        ' '
                    } else {
                        c
                    }
                })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let text = if spot.spotter.is_empty() {
            clean(&spot.comment)
        } else {
            clean(&format!("{} de {}", spot.comment, spot.spotter))
        };
        format!(
            "spot:{},{},{},{},{};",
            clean(&spot.callsign).to_uppercase(),
            clean(spot.mode.as_deref().unwrap_or_default()).to_uppercase(),
            spot.rx_hz,
            spot.color_argb,
            text
        )
    }

    /// Usuwa wszystkie spoty z panoramy (TCI 1.6: `SPOT_CLEAR;`).
    pub fn cmd_clear_spots() -> &'static str {
        "spot_clear;"
    }

    /// Polecenie nadania tekstu CW na transceiverze `trx` (TCI 1.6). Znaki zastrzeżone
    /// protokołu są zastępowane: `:` → `^`, `,` → `~`, `;` → `*`; serwer zamienia je z
    /// powrotem.
    pub fn cmd_send_cw(trx: u8, text: &str) -> String {
        format!("cw_macros:{trx},{};", escape_cw_text(text))
    }

    /// Prędkość makr CW w WPM (`cw_macros_speed:WPM;`), ograniczona do zakresu TCI 2.1 (1..=60 WPM).
    pub fn cmd_cw_speed(wpm: u8) -> String {
        format!("cw_macros_speed:{};", wpm.clamp(1, 60))
    }

    /// Przelicza procent wysterowania TCI `drive` (0..=100%) na moc w watach.
    pub fn drive_percent_to_watts(percent: u32, max_power_watts: f32) -> f32 {
        let max_w = if max_power_watts.is_finite() && max_power_watts > 0.0 {
            max_power_watts
        } else {
            100.0
        };
        (percent.min(100) as f32 / 100.0) * max_w
    }

    /// Przelicza moc w watach na procent wysterowania TCI `drive` (0..=100%).
    pub fn watts_to_drive_percent(watts: f32, max_power_watts: f32) -> u32 {
        let max_w = if max_power_watts.is_finite() && max_power_watts > 0.0 {
            max_power_watts
        } else {
            100.0
        };
        if !watts.is_finite() {
            return 0;
        }
        ((watts / max_w) * 100.0).clamp(0.0, 100.0).round() as u32
    }

    /// Przerwanie nadawania makra CW.
    pub fn cmd_cw_stop() -> &'static str {
        "cw_macros_stop;"
    }

    /// Tłumaczy domenową nazwę trybu [`RigState`] na nazwę protokołu TCI.
    pub fn mode_to_tci(mode: &str) -> String {
        let m = mode.trim().to_uppercase();
        match m.as_str() {
            "PKTUSB" | "DIGU" => "DIGU".to_string(),
            "PKTLSB" | "DIGL" => "DIGL".to_string(),
            "FM" | "NFM" => "NFM".to_string(),
            "USB" => "USB".to_string(),
            "LSB" => "LSB".to_string(),
            "CW" => "CW".to_string(),
            "AM" => "AM".to_string(),
            "SAM" => "SAM".to_string(),
            "DSB" => "DSB".to_string(),
            "SPEC" => "SPEC".to_string(),
            "DRM" => "DRM".to_string(),
            _ => m,
        }
    }

    /// Tłumaczy nazwę trybu TCI na domenową nazwę [`RigState`].
    pub fn tci_to_mode(mode: &str) -> String {
        let m = mode.trim().to_uppercase();
        match m.as_str() {
            "DIGU" => "PKTUSB".to_string(),
            "DIGL" => "PKTLSB".to_string(),
            "NFM" | "WFM" | "FM" => "FM".to_string(),
            "USB" => "USB".to_string(),
            "LSB" => "LSB".to_string(),
            "CW" => "CW".to_string(),
            "AM" => "AM".to_string(),
            "SAM" => "SAM".to_string(),
            "DSB" => "DSB".to_string(),
            "SPEC" => "SPEC".to_string(),
            "DRM" => "DRM".to_string(),
            _ => m,
        }
    }

    /// Parsuje pojedynczą odpowiedź TCI (metoda zgodności wstecznej).
    pub fn parse_message(raw: &str) -> TciMessage {
        let trimmed = raw.trim().trim_end_matches(';');
        Self::decode_instruction(trimmed).unwrap_or_else(|_| TciMessage::Unknown(raw.to_string()))
    }

    /// Dekoduje pojedynczą instrukcję TCI (bez średnika), niezależnie od wielkości liter nazwy polecenia.
    pub fn decode_instruction(raw: &str) -> Result<TciMessage, RigError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(TciMessage::Unknown(String::new()));
        }

        if trimmed.eq_ignore_ascii_case("ready") {
            return Ok(TciMessage::Ready);
        }

        let Some((cmd_raw, rest)) = trimmed.split_once(':') else {
            return Ok(TciMessage::Unknown(trimmed.to_string()));
        };
        let cmd = cmd_raw.trim().to_ascii_lowercase();

        match cmd.as_str() {
            "vfo" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 3 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "vfo instruction requires at least 3 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in vfo: {e}"),
                    })?;
                let vfo = parts[1]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid vfo index in vfo: {e}"),
                    })?;
                let freq_hz = parts[2]
                    .trim()
                    .parse::<u64>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid frequency in vfo: {e}"),
                    })?;
                Ok(TciMessage::Vfo {
                    receiver,
                    vfo,
                    freq_hz,
                })
            }
            "modulation" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "modulation instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in modulation: {e}"),
                    })?;
                let mode = parts[1].trim().to_uppercase();
                if mode.is_empty() {
                    return Err(RigError::Protocol {
                        detail: format!("empty mode in modulation instruction: '{trimmed}'"),
                    });
                }
                Ok(TciMessage::Modulation { receiver, mode })
            }
            "trx" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "trx instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in trx: {e}"),
                    })?;
                let transmitting = parse_tci_bool(parts[1]).ok_or_else(|| RigError::Protocol {
                    detail: format!("invalid boolean in trx instruction: '{trimmed}'"),
                })?;
                Ok(TciMessage::Trx {
                    receiver,
                    transmitting,
                })
            }
            "split_enable" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "split_enable instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in split_enable: {e}"),
                    })?;
                let enabled = parse_tci_bool(parts[1]).ok_or_else(|| RigError::Protocol {
                    detail: format!("invalid boolean in split_enable: '{trimmed}'"),
                })?;
                Ok(TciMessage::SplitEnable { receiver, enabled })
            }
            "rit_enable" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "rit_enable instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in rit_enable: {e}"),
                    })?;
                let enabled = parse_tci_bool(parts[1]).ok_or_else(|| RigError::Protocol {
                    detail: format!("invalid boolean in rit_enable: '{trimmed}'"),
                })?;
                Ok(TciMessage::RitEnable { receiver, enabled })
            }
            "rit_offset" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "rit_offset instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in rit_offset: {e}"),
                    })?;
                let offset_hz = parts[1]
                    .trim()
                    .parse::<i32>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid offset in rit_offset: {e}"),
                    })?;
                Ok(TciMessage::RitOffset {
                    receiver,
                    offset_hz,
                })
            }
            "xit_enable" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "xit_enable instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in xit_enable: {e}"),
                    })?;
                let enabled = parse_tci_bool(parts[1]).ok_or_else(|| RigError::Protocol {
                    detail: format!("invalid boolean in xit_enable: '{trimmed}'"),
                })?;
                Ok(TciMessage::XitEnable { receiver, enabled })
            }
            "xit_offset" => {
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() < 2 {
                    return Err(RigError::Protocol {
                        detail: format!(
                            "xit_offset instruction requires at least 2 arguments: '{trimmed}'"
                        ),
                    });
                }
                let receiver = parts[0]
                    .trim()
                    .parse::<u8>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid receiver index in xit_offset: {e}"),
                    })?;
                let offset_hz = parts[1]
                    .trim()
                    .parse::<i32>()
                    .map_err(|e| RigError::Protocol {
                        detail: format!("invalid offset in xit_offset: {e}"),
                    })?;
                Ok(TciMessage::XitOffset {
                    receiver,
                    offset_hz,
                })
            }
            "drive" => {
                let parts: Vec<&str> = rest.split(',').collect();
                let (receiver, value) = if parts.len() == 1 {
                    let val = parts[0]
                        .trim()
                        .parse::<u32>()
                        .map_err(|e| RigError::Protocol {
                            detail: format!("invalid value in drive: {e}"),
                        })?;
                    (0, val)
                } else {
                    let rx = parts[0]
                        .trim()
                        .parse::<u8>()
                        .map_err(|e| RigError::Protocol {
                            detail: format!("invalid receiver in drive: {e}"),
                        })?;
                    let val = parts[1]
                        .trim()
                        .parse::<u32>()
                        .map_err(|e| RigError::Protocol {
                            detail: format!("invalid value in drive: {e}"),
                        })?;
                    (rx, val)
                };
                Ok(TciMessage::Drive { receiver, value })
            }
            "spot" => {
                // TCI 2.1: `SPOT:callsign,mode,frequency,ARGB,text;` — polecenie wysyłane
                // wyłącznie przez klienta. Serwer zgodny ze specyfikacją go nie odsyła, a ramka
                // niezgodna z formatem jest ignorowana (`Unknown`), zamiast zrywać sesję (H-02).
                let parts: Vec<&str> = rest.splitn(5, ',').collect();
                if let [callsign, mode, freq, color, text] = parts.as_slice()
                    && let Ok(freq_hz) = freq.trim().parse::<u64>()
                {
                    return Ok(TciMessage::Spot {
                        callsign: callsign.trim().to_string(),
                        mode: mode.trim().to_string(),
                        freq_hz,
                        color: color.trim().parse::<u32>().unwrap_or(0xFF00_FF00),
                        text: (*text).to_string(),
                    });
                }
                Ok(TciMessage::Unknown(trimmed.to_string()))
            }
            "cw_macros" => {
                let parts: Vec<&str> = rest.splitn(2, ',').collect();
                if parts.len() == 2 {
                    let trx = parts[0]
                        .trim()
                        .parse::<u8>()
                        .map_err(|e| RigError::Protocol {
                            detail: format!("invalid transceiver index in cw_macros: {e}"),
                        })?;
                    let text = unescape_cw_text(parts[1]);
                    return Ok(TciMessage::CwMacro { trx, text });
                }
                Err(RigError::Protocol {
                    detail: format!(
                        "cw_macros instruction requires at least 2 arguments: '{trimmed}'"
                    ),
                })
            }
            _ => Ok(TciMessage::Unknown(trimmed.to_string())),
        }
    }

    /// Rozbija ramkę tekstową po średniku na listę zdekodowanych instrukcji TCI.
    pub fn decode_frame(text: &str) -> Result<Vec<TciMessage>, RigError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        if !trimmed.ends_with(';') {
            let last_part = match trimmed.rfind(';') {
                Some(idx) => &trimmed[idx + 1..],
                None => trimmed,
            }
            .trim();
            if !last_part.is_empty() {
                // Serwer może przysłać megabajty bez średnika: w opisie wystarczy początek.
                let start: String = last_part.chars().take(80).collect();
                return Err(RigError::Protocol {
                    detail: format!(
                        "incomplete TCI instruction without terminating semicolon: '{start}' ({} bytes)",
                        last_part.len()
                    ),
                });
            }
        }

        let mut instructions = Vec::new();
        for piece in trimmed.split(';') {
            let p = piece.trim();
            if p.is_empty() {
                continue;
            }
            let msg = Self::decode_instruction(p)?;
            instructions.push(msg);
        }
        Ok(instructions)
    }
}

fn parse_tci_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" => Some(true),
        "false" | "0" | "off" => Some(false),
        _ => None,
    }
}

/// Najwięcej ramek przetwarzanych w jednym cyklu odczytu i przed wysłaniem polecenia PTT.
const MAX_FRAMES_PER_CYCLE: usize = 256;

/// Backend CAT dla radiostacji SDR wspierających protokół TCI przez WebSocket.
/// Wiadomość tekstowa TCI z rejestracją ramki TX (diagnostyka `v1.5.0` #9).
fn tci_text_frame(tap: Option<&FrameTap>, text: String) -> tokio_tungstenite::tungstenite::Message {
    if let Some(tap) = tap {
        tap.record(FrameDirection::Tx, text.as_bytes());
    }
    tokio_tungstenite::tungstenite::Message::Text(text.into())
}

/// Ile czekać, aż serwer poda zamienione częstotliwości.
const SWAP_ANSWER_TIME: Duration = Duration::from_millis(1000);

pub struct TciBackend {
    host: String,
    port: u16,
    endpoint: String,
    connect_timeout: Duration,
    send_timeout: Duration,
    short_poll_window: Duration,
    ws_stream: Option<WsStream>,
    state: RigState,
    handshake_completed: bool,
    trx: u8,
    /// Częstotliwości VFO A i B. TCI nie ma wyboru VFO: odbiór to A, a nadawanie w splicie B.
    vfos: VfoPair,
    rit_enabled: bool,
    rit_offset: i32,
    xit_enabled: bool,
    xit_offset: i32,
    pending_messages: VecDeque<TciMessage>,
    discard_late_tx: bool,
    /// Wysłano polecenie PTT, a serwer nie potwierdził jeszcze RX: nadajnik może być włączony.
    ptt_unreleased: bool,
    /// Ramka `trx` własnego odbiornika odebrana po ostatnim odczycie stanu.
    ptt_frame_seen: bool,
    /// Czy stan PTT z ostatniego [`RigBackend::poll`] pochodzi z takiej ramki (`F-HIGH-02`).
    ptt_read_in_poll: bool,
    max_power_watts: f32,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
}

impl TciBackend {
    /// Tworzy nową instancję backendu TCI dla wskazanego hosta i portu.
    ///
    /// Konstruktor nie wykonuje operacji wejścia/wyjścia. Połączenie weryfikowane
    /// jest asynchronicznie przez [`RigBackend::connect`].
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        let host = host.into();
        let endpoint = format!("ws://{host}:{port}");
        Self {
            host,
            port,
            endpoint,
            connect_timeout: Duration::from_secs(5),
            // Mniej niż 1500 ms, po których hub przerywa polecenie: ramka zwalniająca PTT po
            // braku potwierdzenia ma zdążyć wyjść (`10B.1g`, `F-HIGH-02`).
            send_timeout: Duration::from_millis(1200),
            short_poll_window: Duration::from_millis(5),
            ws_stream: None,
            state: RigState {
                connected: false,
                ..Default::default()
            },
            handshake_completed: false,
            trx: 0,
            vfos: VfoPair::default(),
            rit_enabled: false,
            rit_offset: 0,
            xit_enabled: false,
            xit_offset: 0,
            pending_messages: VecDeque::new(),
            discard_late_tx: false,
            ptt_unreleased: false,
            ptt_frame_seen: false,
            ptt_read_in_poll: false,
            max_power_watts: 100.0,
            frame_tap: None,
        }
    }

    /// Konfiguruje moc maksymalną transceivera (w watach) do skalowania parametru `drive` (0..=100%).
    pub fn with_max_power_watts(mut self, max_power_watts: f32) -> Self {
        if max_power_watts.is_finite() && max_power_watts > 0.0 {
            self.max_power_watts = max_power_watts;
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(host: impl Into<String>, port: u16, timeout: Duration) -> Self {
        let mut b = Self::new(host, port);
        b.connect_timeout = timeout;
        b.send_timeout = timeout;
        b.short_poll_window = Duration::from_millis(5);
        b
    }

    /// Sprawdza, czy backend posiada aktywne połączenie WebSocket i ukończony handshake `ready;`.
    pub fn is_connected(&self) -> bool {
        self.handshake_completed && self.ws_stream.is_some()
    }

    fn apply_message(&mut self, msg: &TciMessage) {
        match msg {
            TciMessage::Ready => {
                self.handshake_completed = true;
                self.state.connected = true;
            }
            TciMessage::Vfo {
                receiver,
                vfo,
                freq_hz,
            } => {
                if *receiver != self.trx {
                    return;
                }
                if *vfo <= 1 {
                    self.vfos.set(*vfo == 1, *freq_hz);
                }
                self.state.show_vfos(self.vfos);
            }
            TciMessage::Modulation { receiver, mode } => {
                if *receiver != self.trx {
                    return;
                }
                self.state.mode = TciCodec::tci_to_mode(mode);
            }
            TciMessage::Trx {
                receiver,
                transmitting,
            } => {
                if *receiver != self.trx {
                    return;
                }
                if *transmitting {
                    if self.discard_late_tx {
                        return;
                    }
                } else {
                    self.discard_late_tx = false;
                    self.ptt_unreleased = false;
                }
                self.ptt_frame_seen = true;
                self.state.ptt = *transmitting;
            }
            TciMessage::SplitEnable { receiver, enabled } => {
                if *receiver != self.trx {
                    return;
                }
                self.state.note_split(*enabled);
                self.state.show_vfos(self.vfos);
            }
            TciMessage::RitEnable { receiver, enabled } => {
                if *receiver != self.trx {
                    return;
                }
                self.rit_enabled = *enabled;
                self.state.rit_hz = if *enabled { self.rit_offset } else { 0 };
            }
            TciMessage::RitOffset {
                receiver,
                offset_hz,
            } => {
                if *receiver != self.trx {
                    return;
                }
                self.rit_offset = *offset_hz;
                self.state.rit_hz = if self.rit_enabled { *offset_hz } else { 0 };
            }
            TciMessage::XitEnable { receiver, enabled } => {
                if *receiver != self.trx {
                    return;
                }
                self.xit_enabled = *enabled;
                self.state.xit_hz = if *enabled { self.xit_offset } else { 0 };
            }
            TciMessage::XitOffset {
                receiver,
                offset_hz,
            } => {
                if *receiver != self.trx {
                    return;
                }
                self.xit_offset = *offset_hz;
                self.state.xit_hz = if self.xit_enabled { *offset_hz } else { 0 };
            }
            TciMessage::Drive { receiver, value } => {
                if *receiver != self.trx {
                    return;
                }
                self.state.rf_power_watts =
                    TciCodec::drive_percent_to_watts(*value, self.max_power_watts);
            }
            TciMessage::Spot { .. } | TciMessage::CwMacro { .. } | TciMessage::Unknown(_) => {}
        }
    }

    async fn connect_internal(&mut self) -> Result<(), RigError> {
        self.disconnect_internal().await;
        self.open_session().await
    }

    /// Otwiera WebSocket i czeka na `ready;`. Nie wysyła żadnego polecenia.
    async fn open_session(&mut self) -> Result<(), RigError> {
        self.pending_messages.clear();
        self.discard_late_tx = false;
        self.ptt_frame_seen = false;
        self.state.forget_readings();
        self.state.note_vfo(false);
        self.vfos = VfoPair::default();
        self.rit_enabled = false;
        self.rit_offset = 0;
        self.xit_enabled = false;
        self.xit_offset = 0;

        let url = format!("ws://{}:{}", self.host, self.port);
        // Bez łączenia małych pakietów (`true`): OFF nie czeka na potwierdzenie poprzedniej ramki.
        let connect_fut = tokio_tungstenite::connect_async_with_config(&url, None, true);
        let (mut stream, _) = match tokio::time::timeout(self.connect_timeout, connect_fut).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => {
                return Err(RigError::Connect {
                    endpoint: self.endpoint.clone(),
                    detail: e.to_string(),
                });
            }
            Err(_) => {
                return Err(RigError::Timeout {
                    endpoint: self.endpoint.clone(),
                    operation: "connect",
                });
            }
        };

        let deadline = tokio::time::Instant::now() + self.connect_timeout;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RigError::Timeout {
                    endpoint: self.endpoint.clone(),
                    operation: "ready",
                });
            }
            let remaining = deadline - now;
            let next_msg = match tokio::time::timeout(remaining, stream.next()).await {
                Ok(Some(Ok(msg))) => msg,
                Ok(Some(Err(e))) => {
                    return Err(RigError::Connect {
                        endpoint: self.endpoint.clone(),
                        detail: e.to_string(),
                    });
                }
                Ok(None) => {
                    return Err(RigError::Protocol {
                        detail: "WebSocket stream closed before receiving 'ready;'".to_string(),
                    });
                }
                Err(_) => {
                    return Err(RigError::Timeout {
                        endpoint: self.endpoint.clone(),
                        operation: "ready",
                    });
                }
            };

            match next_msg {
                tokio_tungstenite::tungstenite::Message::Text(text) => {
                    if let Some(tap) = &self.frame_tap {
                        tap.record(FrameDirection::Rx, text.as_bytes());
                    }
                    let instructions = TciCodec::decode_frame(&text)?;
                    let mut found_ready = false;
                    for instr in instructions {
                        if instr == TciMessage::Ready {
                            found_ready = true;
                        }
                        self.apply_message(&instr);
                    }
                    if found_ready {
                        self.ws_stream = Some(stream);
                        self.handshake_completed = true;
                        self.state.connected = true;
                        return Ok(());
                    }
                }
                tokio_tungstenite::tungstenite::Message::Ping(payload) => {
                    if let Err(e) = stream
                        .send(tokio_tungstenite::tungstenite::Message::Pong(payload))
                        .await
                    {
                        return Err(RigError::Connect {
                            endpoint: self.endpoint.clone(),
                            detail: e.to_string(),
                        });
                    }
                }
                tokio_tungstenite::tungstenite::Message::Close(_) => {
                    return Err(RigError::Protocol {
                        detail: "received Close frame before receiving 'ready;'".to_string(),
                    });
                }
                tokio_tungstenite::tungstenite::Message::Binary(payload) => {
                    if let Some(tap) = &self.frame_tap {
                        tap.record_binary_len(FrameDirection::Rx, payload.len());
                    }
                    return Err(RigError::Protocol {
                        detail: "unexpected binary frame during handshake".to_string(),
                    });
                }
                tokio_tungstenite::tungstenite::Message::Pong(_)
                | tokio_tungstenite::tungstenite::Message::Frame(_) => {}
            }
        }
    }

    /// Gniazdo zerwane albo rozsynchronizowane. Stan PTT zostaje: utrata łącza nie dowodzi RX.
    fn drop_connection(&mut self) {
        self.ws_stream = None;
        self.handshake_completed = false;
        self.state.connected = false;
    }

    fn connection_lost(&mut self, detail: String) -> RigError {
        self.drop_connection();
        RigError::Connect {
            endpoint: self.endpoint.clone(),
            detail,
        }
    }

    fn protocol_lost(&mut self, detail: &str) -> RigError {
        self.drop_connection();
        RigError::Protocol {
            detail: detail.to_string(),
        }
    }

    /// Odebrana ramka w diagnostyce. Jedyne miejsce po powitaniu, więc odpowiedzi na PTT są
    /// zapisane tak samo jak odczyty (`V150-L4`) i nigdy dwa razy.
    fn note_received(&self, message: &tokio_tungstenite::tungstenite::Message) {
        use tokio_tungstenite::tungstenite::Message;
        let Some(tap) = &self.frame_tap else { return };
        match message {
            Message::Text(text) => tap.record(FrameDirection::Rx, text.as_bytes()),
            Message::Binary(payload) => {
                tap.record_binary_len(FrameDirection::Rx, payload.len());
            }
            _ => {}
        }
    }

    /// Następna ramka z serwera; `None` po upływie `limit`. Gniazdo zostaje w `self.ws_stream`
    /// także wtedy, gdy wywołujący przerwie oczekiwanie (`10B.1g`, `F-HIGH-02`).
    async fn next_frame(
        &mut self,
        limit: Duration,
    ) -> Result<Option<tokio_tungstenite::tungstenite::Message>, RigError> {
        let Some(stream) = self.ws_stream.as_mut() else {
            return Err(RigError::NotConnected);
        };
        match tokio::time::timeout(limit, stream.next()).await {
            Ok(Some(Ok(message))) => {
                self.note_received(&message);
                Ok(Some(message))
            }
            Ok(Some(Err(e))) => Err(self.connection_lost(e.to_string())),
            Ok(None) => Err(self.connection_lost("WebSocket stream closed".to_string())),
            Err(_) => Ok(None),
        }
    }

    /// Wysyła ramkę w limicie `send_timeout`. Błąd i przekroczenie czasu zamykają gniazdo:
    /// żadne z nich nie jest traktowane jak wysłane polecenie (H-02).
    async fn send_frame(
        &mut self,
        message: tokio_tungstenite::tungstenite::Message,
        operation: &'static str,
    ) -> Result<(), RigError> {
        let Some(stream) = self.ws_stream.as_mut() else {
            return Err(RigError::NotConnected);
        };
        match tokio::time::timeout(self.send_timeout, stream.send(message)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(self.connection_lost(e.to_string())),
            Err(_) => {
                self.drop_connection();
                Err(RigError::Timeout {
                    endpoint: self.endpoint.clone(),
                    operation,
                })
            }
        }
    }

    /// Jedna próba wysłania `trx:…,false;` istniejącym gniazdem, bez czekania na potwierdzenie.
    async fn send_release_frame(&mut self) -> bool {
        let frame = tci_text_frame(self.frame_tap.as_ref(), format!("trx:{},false;", self.trx));
        let Some(stream) = self.ws_stream.as_mut() else {
            return false;
        };
        matches!(
            tokio::time::timeout(Duration::from_millis(200), stream.send(frame)).await,
            Ok(Ok(()))
        )
    }

    async fn disconnect_internal(&mut self) {
        if self.state.ptt || self.ptt_unreleased {
            // Gniazdo zniknęło w trakcie nadawania: zwolnienie idzie nowym połączeniem. Limit
            // mieści się w 500 ms, które sesja daje na rozłączenie przed ponownym łączeniem.
            if self.ws_stream.is_none() {
                let _ = tokio::time::timeout(Duration::from_millis(250), self.open_session()).await;
            }
            if self.send_release_frame().await {
                self.ptt_unreleased = false;
            }
        }
        if let Some(mut stream) = self.ws_stream.take() {
            let _ = tokio::time::timeout(
                Duration::from_millis(200),
                stream.send(tokio_tungstenite::tungstenite::Message::Close(None)),
            )
            .await;
        }
        self.handshake_completed = false;
        self.state.connected = false;
        self.state.ptt = false;
        self.discard_late_tx = false;
        self.ptt_frame_seen = false;
        self.ptt_read_in_poll = false;
        self.pending_messages.clear();
    }

    /// Zamiana częstotliwości VFO A i B dwoma poleceniami `vfo`: TCI nie ma jednego. Program
    /// pokaże ją dopiero wtedy, gdy serwer poda nowe wartości.
    async fn swap_vfos(&mut self) -> Result<(), RigError> {
        let VfoPair { a, b } = self.vfos;
        if a == 0 || b == 0 {
            return Err(RigError::Protocol {
                detail: "the TCI server has not reported both VFO frequencies".to_string(),
            });
        }
        // Najpierw VFO nadawcze splitu.
        for (vfo, hz) in [(1, a), (0, b)] {
            let text = format!("vfo:{},{vfo},{hz};", self.trx);
            let frame = tci_text_frame(self.frame_tap.as_ref(), text);
            self.send_frame(frame, "execute").await?;
        }
        let deadline = tokio::time::Instant::now() + SWAP_ANSWER_TIME;
        while self.vfos != (VfoPair { a: b, b: a }) {
            if tokio::time::Instant::now() >= deadline {
                return Err(RigError::Protocol {
                    detail: "the TCI server did not confirm the exchange of VFO A and B"
                        .to_string(),
                });
            }
            // Odczyt zdejmuje znacznik świeżego PTT, a tu nikt o PTT nie pyta.
            let fresh = self.ptt_read_in_poll;
            self.poll_internal().await?;
            self.ptt_frame_seen |= self.ptt_read_in_poll;
            self.ptt_read_in_poll = fresh;
        }
        Ok(())
    }

    async fn poll_internal(&mut self) -> Result<RigState, RigError> {
        use tokio_tungstenite::tungstenite::Message;

        self.ptt_read_in_poll = false;
        if !self.is_connected() {
            return Err(RigError::NotConnected);
        }

        let mut messages_processed = 0;
        while messages_processed < MAX_FRAMES_PER_CYCLE {
            if let Some(msg) = self.pending_messages.pop_front() {
                self.apply_message(&msg);
                messages_processed += 1;
                continue;
            }
            let Some(message) = self.next_frame(self.short_poll_window).await? else {
                break;
            };
            match message {
                Message::Text(text) => match TciCodec::decode_frame(&text) {
                    Ok(instructions) => self.pending_messages.extend(instructions),
                    Err(e) => {
                        self.drop_connection();
                        return Err(e);
                    }
                },
                Message::Ping(payload) => {
                    self.send_frame(Message::Pong(payload), "pong").await?;
                }
                Message::Close(_) => {
                    return Err(self.protocol_lost("received Close frame from TCI server"));
                }
                Message::Binary(_) => {
                    return Err(self.protocol_lost("unexpected binary frame in TCI"));
                }
                Message::Pong(_) | Message::Frame(_) => {}
            }
        }
        self.ptt_read_in_poll = std::mem::take(&mut self.ptt_frame_seen);
        Ok(self.state.clone())
    }

    /// PTT OFF (`10B.1g`, `F-HIGH-02`): gdy nadajnik może być włączony, a połączenia nie ma albo
    /// zerwało się w trakcie polecenia, idzie (raz) nowym połączeniem, bo jest idempotentne.
    /// PTT ON nigdy nie jest ponawiane.
    async fn release_ptt(&mut self) -> Result<(), RigError> {
        if self.is_connected() {
            let result = self.exchange_ptt(false).await;
            if result.is_ok() || self.is_connected() {
                return result;
            }
        }
        if !(self.state.ptt || self.ptt_unreleased) {
            return Err(RigError::NotConnected);
        }
        self.open_session().await?;
        self.exchange_ptt(false).await
    }

    /// Jedno polecenie PTT. Nieudane ON wysyła `trx:…,false;` i nie zostawia świeżego odczytu
    /// odbioru: serwer mógł zacząć nadawać.
    async fn exchange_ptt(&mut self, target: bool) -> Result<(), RigError> {
        let result = self.exchange_ptt_frames(target).await;
        if target && result.is_err() {
            self.send_release_frame().await;
            self.discard_late_tx = true;
            self.ptt_frame_seen = false;
        }
        result
    }

    /// Wysyła polecenie PTT i czeka na potwierdzenie ramką `trx`. Stan `state.ptt` zmienia
    /// wyłącznie ramka z serwera: brak potwierdzenia nie jest stanem RX.
    async fn exchange_ptt_frames(&mut self, target: bool) -> Result<(), RigError> {
        use tokio_tungstenite::tungstenite::Message;

        // Zaległe ramki `trx` nie mogą potwierdzić nowego polecenia.
        let is_own_trx = |msg: &TciMessage, trx: u8| matches!(msg, TciMessage::Trx { receiver, .. } if *receiver == trx);
        while let Some(msg) = self.pending_messages.pop_front() {
            if !is_own_trx(&msg, self.trx) {
                self.apply_message(&msg);
            }
        }
        // PTT OFF nie czeka na ramki, których jeszcze nie ma: zdejmuje tylko już odebrane.
        let settle = if target {
            Duration::from_millis(5)
        } else {
            Duration::ZERO
        };
        for _ in 0..MAX_FRAMES_PER_CYCLE {
            match self.next_frame(settle).await? {
                None => break,
                Some(Message::Text(text)) => {
                    for msg in TciCodec::decode_frame(&text).unwrap_or_default() {
                        if !is_own_trx(&msg, self.trx) {
                            self.apply_message(&msg);
                        }
                    }
                }
                Some(Message::Ping(payload)) => {
                    self.send_frame(Message::Pong(payload), "pong").await?;
                }
                Some(Message::Close(_)) => {
                    return Err(
                        self.protocol_lost("received Close frame before sending PTT command")
                    );
                }
                Some(_) => {}
            }
        }

        // Przed wysłaniem: także przerwane polecenie mogło dotrzeć do serwera.
        self.ptt_unreleased = true;
        self.ptt_frame_seen = false;
        let frame = tci_text_frame(
            self.frame_tap.as_ref(),
            format!("trx:{},{target};", self.trx),
        );
        self.send_frame(frame, "execute_set_ptt_send").await?;

        let deadline = tokio::time::Instant::now() + self.send_timeout;
        // Serwer podał stan przeciwny do żądanego. Może to być spóźniona ramka sprzed
        // polecenia, więc rozstrzyga dopiero koniec czekania.
        let mut opposite = false;
        loop {
            let time_left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if time_left.is_zero() {
                break;
            }
            let Some(message) = self.next_frame(time_left).await? else {
                break;
            };
            match message {
                Message::Text(text) => {
                    let mut answer = None;
                    for msg in TciCodec::decode_frame(&text)? {
                        if let TciMessage::Trx {
                            receiver,
                            transmitting,
                        } = msg
                            && receiver == self.trx
                        {
                            answer = Some(transmitting);
                        } else {
                            self.apply_message(&msg);
                        }
                    }
                    let Some(transmitting) = answer else {
                        continue;
                    };
                    self.state.ptt = transmitting;
                    self.ptt_frame_seen = true;
                    if transmitting != target {
                        opposite = true;
                        continue;
                    }
                    if !target {
                        self.ptt_unreleased = false;
                        self.discard_late_tx = false;
                    }
                    return Ok(());
                }
                Message::Ping(payload) => {
                    self.send_frame(Message::Pong(payload), "pong").await?;
                }
                Message::Close(_) => {
                    return Err(self.protocol_lost("received Close frame during PTT confirmation"));
                }
                Message::Binary(_) => {
                    return Err(
                        self.protocol_lost("unexpected binary frame during PTT confirmation")
                    );
                }
                Message::Pong(_) | Message::Frame(_) => {}
            }
        }

        if opposite {
            return Err(RigError::Protocol {
                detail: format!("TCI server rejected PTT transition to {target}"),
            });
        }
        Err(RigError::Timeout {
            endpoint: self.endpoint.clone(),
            operation: "set_ptt_confirmation",
        })
    }

    async fn execute_cmd(&mut self, command: &RigCommand) -> Result<(), RigError> {
        if matches!(command, RigCommand::SetPtt(false)) {
            return self.release_ptt().await;
        }
        if !self.is_connected() {
            return Err(RigError::NotConnected);
        }

        if !self.capabilities().supports(command) {
            let cmd_name = match command {
                RigCommand::SetPassband(_) => "SetPassband",
                _ => "Unknown",
            };
            return Err(RigError::Unsupported {
                backend: CatBackendKind::Tci,
                command: cmd_name,
            });
        }

        let frame_text = match command {
            RigCommand::SetPtt(target_ptt) => {
                return self.exchange_ptt(*target_ptt).await;
            }
            RigCommand::SetFrequency(hz) => {
                format!("vfo:{},0,{hz};", self.trx)
            }
            RigCommand::SetSplitFrequency(hz) => {
                format!("vfo:{},1,{hz};", self.trx)
            }
            RigCommand::SetMode { mode, .. } => {
                // TCI rozdziela polecenia znakiem `;` i nie rozróżnia wielkości liter, więc
                // nieznany tryb nie może przenieść kolejnego polecenia (np. `trx:0,true`).
                let mode = crate::cat::rig::validate_mode_token(mode)?;
                let tci_mode = TciCodec::mode_to_tci(&mode);
                format!("modulation:{},{tci_mode};", self.trx)
            }
            RigCommand::SetSplit { enabled, .. } => {
                format!("split_enable:{},{enabled};", self.trx)
            }
            RigCommand::SetVfo(vfo) => {
                if vfo != "0" && vfo_choice(vfo) != Some(false) {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::Tci,
                        command: "SetVfo",
                    });
                }
                return Ok(());
            }
            RigCommand::SwapVfo => return self.swap_vfos().await,
            RigCommand::SetRit(hz) => {
                if *hz != 0 {
                    format!("rit_enable:{},true;rit_offset:{},{hz};", self.trx, self.trx)
                } else {
                    format!("rit_enable:{},false;rit_offset:{},0;", self.trx, self.trx)
                }
            }
            RigCommand::SetXit(hz) => {
                if *hz != 0 {
                    format!("xit_enable:{},true;xit_offset:{},{hz};", self.trx, self.trx)
                } else {
                    format!("xit_enable:{},false;xit_offset:{},0;", self.trx, self.trx)
                }
            }
            RigCommand::SetPower(watts) => {
                let p = TciCodec::watts_to_drive_percent(*watts, self.max_power_watts);
                format!("drive:{},{p};", self.trx)
            }
            RigCommand::SetPassband(_) => {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::Tci,
                    command: "SetPassband",
                });
            }
            RigCommand::ShowSpot(spot) => TciCodec::cmd_add_spot(spot),
            RigCommand::ClearSpots => TciCodec::cmd_clear_spots().to_string(),
            RigCommand::SendCw(text) => TciCodec::cmd_send_cw(self.trx, text),
            RigCommand::StopCw => TciCodec::cmd_cw_stop().to_string(),
            RigCommand::SetCwSpeed(wpm) => TciCodec::cmd_cw_speed(*wpm),
        };

        let frame = tci_text_frame(self.frame_tap.as_ref(), frame_text);
        self.send_frame(frame, "execute").await
    }

    /// Asynchroniczne sprawdzenie dostępności i poprawności protokołu TCI (handshake `ready;`).
    pub async fn probe(host: &str, port: u16) -> Result<(), RigError> {
        let endpoint = format!("ws://{host}:{port}");
        let timeout = Duration::from_secs(5);
        let connect_fut = tokio_tungstenite::connect_async(&endpoint);
        let (mut stream, _) = match tokio::time::timeout(timeout, connect_fut).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => {
                return Err(RigError::Connect {
                    endpoint,
                    detail: e.to_string(),
                });
            }
            Err(_) => {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "connect",
                });
            }
        };

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "probe",
                });
            }
            let remaining = deadline - now;
            let next_msg = match tokio::time::timeout(remaining, stream.next()).await {
                Ok(Some(Ok(msg))) => msg,
                Ok(Some(Err(e))) => {
                    return Err(RigError::Connect {
                        endpoint,
                        detail: e.to_string(),
                    });
                }
                Ok(None) => {
                    return Err(RigError::Protocol {
                        detail: "connection closed before 'ready;' during probe".to_string(),
                    });
                }
                Err(_) => {
                    return Err(RigError::Timeout {
                        endpoint,
                        operation: "probe",
                    });
                }
            };

            match next_msg {
                tokio_tungstenite::tungstenite::Message::Text(text) => {
                    let instructions = TciCodec::decode_frame(&text)?;
                    if instructions.contains(&TciMessage::Ready) {
                        let _ = tokio::time::timeout(
                            Duration::from_millis(200),
                            stream.send(tokio_tungstenite::tungstenite::Message::Close(None)),
                        )
                        .await;
                        return Ok(());
                    }
                }
                tokio_tungstenite::tungstenite::Message::Ping(payload) => {
                    let _ = stream
                        .send(tokio_tungstenite::tungstenite::Message::Pong(payload))
                        .await;
                }
                tokio_tungstenite::tungstenite::Message::Close(_) => {
                    return Err(RigError::Protocol {
                        detail: "received Close frame before 'ready;' during probe".to_string(),
                    });
                }
                tokio_tungstenite::tungstenite::Message::Binary(_) => {
                    return Err(RigError::Protocol {
                        detail: "unexpected binary frame during probe".to_string(),
                    });
                }
                tokio_tungstenite::tungstenite::Message::Pong(_)
                | tokio_tungstenite::tungstenite::Message::Frame(_) => {}
            }
        }
    }
}

impl Drop for TciBackend {
    fn drop(&mut self) {
        if self.state.ptt || self.ptt_unreleased {
            self.state.ptt = false;
            if let Some(mut stream) = self.ws_stream.take()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                let frame =
                    tci_text_frame(self.frame_tap.as_ref(), format!("trx:{},false;", self.trx));
                handle.spawn(async move {
                    let _ =
                        tokio::time::timeout(Duration::from_millis(200), stream.send(frame)).await;
                });
            }
        }
    }
}

impl RigBackend for TciBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        self.frame_tap = Some(tap.with_encoding(FrameEncoding::Text));
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Tci
    }

    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities {
            frequency: true,
            mode: true,
            passband: false,
            split: true,
            split_frequency: true,
            ptt: true,
            vfo: true,
            vfo_button: crate::cat::rig::VfoButton::Swap,
            rit: true,
            xit: true,
            power: true,
            s_meter: false,
            spots: true,
        }
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(self.connect_internal())
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(self.poll_internal())
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(self.execute_cmd(command))
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.disconnect_internal())
    }

    fn ptt_reading_fresh(&self) -> bool {
        self.ptt_read_in_poll
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            Self::probe(&self.host, self.port).await?;
            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("TCI ({}:{})", self.host, self.port)),
                model: None,
                firmware: None,
                capabilities: self.capabilities(),
                state: None,
                safe_diagnostic: format!(
                    "Połączenie z TCI ({}:{}) powiodło się",
                    self.host, self.port
                ),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// H-02: TCI 2.1 opisuje `SPOT:callsign,mode,frequency,ARGB,text;` jako polecenie
    /// wysyłane wyłącznie przez klienta. Taka ramka od serwera (albo zniekształcona) nie
    /// może przerwać dekodowania pozostałych instrukcji ani zerwać sesji.
    #[test]
    fn tci_spot_frames_never_break_the_frame_or_the_session() {
        let frame =
            TciCodec::decode_frame("vfo:0,0,14074000;spot:SP9ABC,CW,14025000,4294916912,CQ;")
                .expect("a spot from the server never breaks the frame");
        assert_eq!(frame.len(), 2);
        let frame = TciCodec::decode_frame("spot:garbage;trx:0,false;")
            .expect("a malformed spot never breaks the frame");
        assert!(matches!(frame[0], TciMessage::Unknown(_)));
        assert!(matches!(frame[1], TciMessage::Trx { .. }));

        // Ramka nadawana przez program jest dekodowana zgodnie ze specyfikacją.
        let spot = crate::cat::rig::PanadapterSpot {
            callsign: "SP9ABC".to_string(),
            rx_hz: 14_025_000,
            tx_hz: None,
            mode: Some("CW".to_string()),
            color_argb: 0xFFFF_3B30,
            spotter: "SP3XYZ".to_string(),
            comment: "CQ".to_string(),
            lifetime_secs: 3600,
        };
        let encoded = TciProtocol::cmd_add_spot(&spot);
        assert_eq!(
            TciCodec::decode_instruction(encoded.trim_end_matches(';')).unwrap(),
            TciMessage::Spot {
                callsign: "SP9ABC".to_string(),
                mode: "CW".to_string(),
                freq_hz: 14_025_000,
                color: 0xFFFF_3B30,
                text: "CQ de SP3XYZ".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn tci_backend_sends_spot_and_clear_frames_to_the_sdr() {
        let (frames_tx, mut frames_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (port, server_handle) = spawn_mock_tci_server(move |mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let _ = frames_tx.send(text.to_string());
            }
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");
        assert!(backend.capabilities().spots);
        let spot = crate::cat::rig::PanadapterSpot {
            callsign: "SP9ABC".to_string(),
            rx_hz: 14_025_000,
            tx_hz: None,
            mode: Some("CW".to_string()),
            color_argb: 0xFFFF_3B30,
            spotter: String::new(),
            comment: "CQ".to_string(),
            lifetime_secs: 3600,
        };
        backend
            .execute(&RigCommand::ShowSpot(Box::new(spot)))
            .await
            .expect("spot");
        backend
            .execute(&RigCommand::ClearSpots)
            .await
            .expect("clear");
        let first = tokio::time::timeout(Duration::from_secs(2), frames_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let second = tokio::time::timeout(Duration::from_secs(2), frames_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first, "spot:SP9ABC,CW,14025000,4294916912,CQ;");
        assert_eq!(second, "spot_clear;");
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[test]
    fn cw_macro_commands_follow_tci_1_6() {
        // TCI 1.6: cw_macros:<numer transceivera>,<tekst>; znaki zastrzeżone zastępowane.
        assert_eq!(
            TciCodec::cmd_send_cw(0, "TU RA6LH 599: 004, K; |SK|"),
            "cw_macros:0,TU RA6LH 599^ 004~ K* |SK|;"
        );
        assert_eq!(TciCodec::cmd_send_cw(1, "CQ\nTEST"), "cw_macros:1,CQTEST;");
        assert_eq!(TciCodec::cmd_cw_speed(28), "cw_macros_speed:28;");
        assert_eq!(TciCodec::cmd_cw_stop(), "cw_macros_stop;");
    }

    #[test]
    fn cw_macro_is_parsed_with_the_transceiver_index_and_unescaped_text() {
        let parsed = TciCodec::decode_instruction("cw_macros:0,TU 599^ 004~ K").unwrap();
        assert_eq!(
            parsed,
            TciMessage::CwMacro {
                trx: 0,
                text: "TU 599: 004, K".to_string()
            }
        );
    }
    use std::future::Future;
    use tokio_tungstenite::tungstenite::Message;

    async fn spawn_mock_tci_server<F, Fut>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
    where
        F: FnOnce(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Fut
            + Send
            + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind listener");
        let port = listener.local_addr().expect("local_addr").port();
        let handle = tokio::spawn(async move {
            if let Ok((tcp_stream, _)) = listener.accept().await
                && let Ok(ws_stream) = tokio_tungstenite::accept_async(tcp_stream).await
            {
                handler(ws_stream).await;
            }
        });
        (port, handle)
    }

    #[test]
    fn test_tci_formatters() {
        assert_eq!(
            TciProtocol::cmd_set_vfo(0, 0, 14_074_000),
            "vfo:0,0,14074000;"
        );
        assert_eq!(TciProtocol::cmd_set_mode(0, "usb"), "modulation:0,USB;");
        assert_eq!(TciProtocol::cmd_set_trx(0, true), "trx:0,true;");
        let spot = crate::cat::rig::PanadapterSpot {
            callsign: "sp6ina".to_string(),
            rx_hz: 14_025_000,
            tx_hz: Some(14_027_000),
            mode: Some("cw".to_string()),
            color_argb: 0x00FF_0000,
            spotter: "SP3XYZ".to_string(),
            comment: "UP 2, tnx; QSX: 14027".to_string(),
            lifetime_secs: 3600,
        };
        assert_eq!(
            TciProtocol::cmd_add_spot(&spot),
            "spot:SP6INA,CW,14025000,16711680,UP 2 tnx QSX 14027 de SP3XYZ;"
        );
        assert_eq!(TciProtocol::cmd_clear_spots(), "spot_clear;");
    }

    #[test]
    fn test_tci_parser() {
        let msg = TciProtocol::parse_message("vfo:0,0,7074000;");
        assert_eq!(
            msg,
            TciMessage::Vfo {
                receiver: 0,
                vfo: 0,
                freq_hz: 7_074_000
            }
        );

        let msg_mod = TciProtocol::parse_message("modulation:0,CW;");
        assert_eq!(
            msg_mod,
            TciMessage::Modulation {
                receiver: 0,
                mode: "CW".to_string()
            }
        );

        let msg_trx = TciProtocol::parse_message("trx:0,true;");
        assert_eq!(
            msg_trx,
            TciMessage::Trx {
                receiver: 0,
                transmitting: true
            }
        );
    }

    #[test]
    fn test_tci_codec_table() {
        let frame = "vfo:0,0,14074000;modulation:0,DIGU;trx:0,false;split_enable:0,true;ready;";
        let decoded = TciCodec::decode_frame(frame).expect("decode_frame");
        assert_eq!(
            decoded,
            vec![
                TciMessage::Vfo {
                    receiver: 0,
                    vfo: 0,
                    freq_hz: 14_074_000
                },
                TciMessage::Modulation {
                    receiver: 0,
                    mode: "DIGU".to_string()
                },
                TciMessage::Trx {
                    receiver: 0,
                    transmitting: false
                },
                TciMessage::SplitEnable {
                    receiver: 0,
                    enabled: true
                },
                TciMessage::Ready,
            ]
        );

        // Puste fragmenty
        let empty_decoded = TciCodec::decode_frame(";;  ;").expect("empty fragments");
        assert_eq!(empty_decoded, [] as [TciMessage; 0]);

        // Niekompletna instrukcja bez średnika
        let incomplete = TciCodec::decode_frame("vfo:0,0,14074000;incomplete_cmd");
        assert!(matches!(incomplete, Err(RigError::Protocol { .. })));

        // Błędne argumenty liczbowe
        let bad_num = TciCodec::decode_frame("vfo:0,abc,14074000;");
        assert!(matches!(bad_num, Err(RigError::Protocol { .. })));

        // Błędny bool
        let bad_bool = TciCodec::decode_frame("trx:0,not_a_bool;");
        assert!(matches!(bad_bool, Err(RigError::Protocol { .. })));

        // Nieznana instrukcja zachowana jako Unknown
        let unknown = TciCodec::decode_frame("volume:0,-20;").expect("unknown parsed");
        assert_eq!(
            unknown,
            vec![TciMessage::Unknown("volume:0,-20".to_string())]
        );

        // Mapowanie trybów
        assert_eq!(TciCodec::mode_to_tci("pktusb"), "DIGU");
        assert_eq!(TciCodec::mode_to_tci("pktlsb"), "DIGL");
        assert_eq!(TciCodec::mode_to_tci("fm"), "NFM");
        assert_eq!(TciCodec::tci_to_mode("DIGU"), "PKTUSB");
        assert_eq!(TciCodec::tci_to_mode("DIGL"), "PKTLSB");
        assert_eq!(TciCodec::tci_to_mode("NFM"), "FM");
    }

    #[tokio::test]
    async fn tci_connect_waits_for_ready() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("vfo:0,0,14074000;modulation:0,USB;".into()))
                .await
                .expect("send initial");
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        assert!(!backend.is_connected());

        backend.connect().await.expect("connect succeeds");
        assert!(backend.is_connected());

        let state = backend.poll().await.expect("poll succeeds");
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "USB");
        assert!(state.connected);

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_connect_times_out_without_ready() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("vfo:0,0,14074000;".into()))
                .await
                .expect("send without ready");
            // Nie wysyła ready;, czeka na rozłączenie przez timeout klienta
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(100));
        let res = backend.connect().await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        assert!(!backend.is_connected());

        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_poll_applies_notifications() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            // Kolejne powiadomienia
            ws.send(Message::Text(
                "vfo:0,0,7074000;modulation:0,CW;trx:0,true;split_enable:0,true;rit_enable:0,true;rit_offset:0,150;xit_enable:0,true;xit_offset:0,-200;drive:0,80;".into()
            ))
            .await
            .expect("send notifications");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 7_074_000);
        assert_eq!(state.mode, "CW");
        assert!(state.ptt);
        assert!(state.split_enabled);
        assert_eq!(state.rit_hz, 150);
        assert_eq!(state.xit_hz, -200);
        assert!((state.rf_power_watts - 80.0).abs() < f32::EPSILON);

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_execute_sends_expected_frames() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");

            let mut received = Vec::new();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    received.push(text.clone());
                    if text == "trx:0,true;" {
                        ws.send(Message::Text("trx:0,true;".into()))
                            .await
                            .expect("send trx confirm");
                    }
                    if received.len() == 10 {
                        break;
                    }
                }
            }
            assert_eq!(
                received,
                vec![
                    "vfo:0,0,14074000;".to_string(),
                    "vfo:0,1,14075000;".to_string(),
                    "modulation:0,USB;".to_string(),
                    "modulation:0,DIGU;".to_string(),
                    "modulation:0,NFM;".to_string(),
                    "trx:0,true;".to_string(),
                    "split_enable:0,true;".to_string(),
                    "rit_enable:0,true;rit_offset:0,120;".to_string(),
                    "rit_enable:0,false;rit_offset:0,0;".to_string(),
                    "drive:0,65;".to_string(),
                ]
            );
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetFrequency(14_074_000))
            .await
            .expect("set freq");
        backend
            .execute(&RigCommand::SetSplitFrequency(14_075_000))
            .await
            .expect("set split freq");
        backend
            .execute(&RigCommand::SetMode {
                mode: "USB".to_string(),
                passband_hz: 2400,
            })
            .await
            .expect("set mode USB");
        backend
            .execute(&RigCommand::SetMode {
                mode: "PKTUSB".to_string(),
                passband_hz: 3000,
            })
            .await
            .expect("set mode PKTUSB");
        backend
            .execute(&RigCommand::SetMode {
                mode: "FM".to_string(),
                passband_hz: 15000,
            })
            .await
            .expect("set mode FM");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("set PTT");
        backend
            .execute(&RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            })
            .await
            .expect("set split");
        // TCI nie ma wyboru VFO: program odmawia i niczego nie wysyła.
        let select = RigCommand::SetVfo("VFOB".to_string());
        assert!(matches!(
            backend.execute(&select).await,
            Err(RigError::Unsupported { .. })
        ));
        backend
            .execute(&RigCommand::SetRit(120))
            .await
            .expect("set RIT");
        backend
            .execute(&RigCommand::SetRit(0))
            .await
            .expect("clear RIT");
        backend
            .execute(&RigCommand::SetPower(65.0))
            .await
            .expect("set power");

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_unsupported_commands() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPassband(500)).await;
        assert_eq!(
            res,
            Err(RigError::Unsupported {
                backend: CatBackendKind::Tci,
                command: "SetPassband",
            })
        );

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_splits_multi_command_frames() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Text(
                "vfo:0,0,14074000;modulation:0,DIGU;trx:0,false;drive:0,100;".into(),
            ))
            .await
            .expect("send multi frame");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "PKTUSB");
        assert!(!state.ptt);
        assert!((state.rf_power_watts - 100.0).abs() < f32::EPSILON);

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_close_frame_is_error() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Close(None)).await.expect("send close");
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let poll_res = backend.poll().await;
        assert!(matches!(poll_res, Err(RigError::Protocol { .. })));
        assert!(!backend.is_connected());

        assert_eq!(backend.poll().await, Err(RigError::NotConnected));
        assert_eq!(
            backend.execute(&RigCommand::SetPtt(false)).await,
            Err(RigError::NotConnected)
        );

        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ping_receives_pong() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Ping(vec![0xAA, 0xBB].into()))
                .await
                .expect("send ping");
            if let Some(Ok(Message::Pong(payload))) = ws.next().await {
                assert_eq!(payload.as_ref(), &[0xAA, 0xBB]);
            } else {
                panic!("expected Pong frame");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let _ = backend.poll().await.expect("poll");

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_probe_ok_and_timeout() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            let _ = ws.next().await;
        })
        .await;

        let probe_ok = TciBackend::probe("127.0.0.1", port).await;
        assert!(probe_ok.is_ok());

        // Port bez aktywnego nasłuchiwania -> błąd połączenia
        let probe_err = TciBackend::probe("127.0.0.1", 1).await;
        assert!(matches!(probe_err, Err(RigError::Connect { .. })));

        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_poll_without_connect_is_not_connected() {
        let mut backend = TciBackend::new("127.0.0.1", 40001);
        assert_eq!(backend.poll().await, Err(RigError::NotConnected));
    }

    #[tokio::test]
    async fn tci_execute_without_connect_is_not_connected() {
        let mut backend = TciBackend::new("127.0.0.1", 40001);
        assert_eq!(
            backend.execute(&RigCommand::SetPtt(true)).await,
            Err(RigError::NotConnected)
        );
    }

    #[tokio::test]
    async fn tci_disconnect_is_idempotent() {
        let mut backend = TciBackend::new("127.0.0.1", 40001);
        backend.disconnect().await;
        backend.disconnect().await;
        backend.disconnect().await;
        assert!(!backend.is_connected());
    }

    #[test]
    fn tci_kind_and_capabilities() {
        let backend = TciBackend::new("127.0.0.1", 40001);
        assert_eq!(backend.kind(), CatBackendKind::Tci);

        let caps = backend.capabilities();
        assert!(caps.frequency);
        assert!(caps.mode);
        assert!(!caps.passband);
        assert!(caps.split);
        assert!(caps.split_frequency);
        assert!(caps.ptt);
        assert!(caps.vfo);
        assert!(caps.rit);
        assert!(caps.xit);
        assert!(caps.power);
        assert!(!caps.s_meter);

        assert!(caps.supports(&RigCommand::SetFrequency(14_074_000)));
        assert!(caps.supports(&RigCommand::SetSplitFrequency(14_075_000)));
        assert!(caps.supports(&RigCommand::SetMode {
            mode: "CW".to_string(),
            passband_hz: 500
        }));
        assert!(!caps.supports(&RigCommand::SetPassband(500)));
        assert!(caps.supports(&RigCommand::SetSplit {
            enabled: true,
            tx_vfo: "VFOB".to_string()
        }));
        assert!(caps.supports(&RigCommand::SetPtt(true)));
        assert!(caps.supports(&RigCommand::SetVfo("VFOA".to_string())));
        assert!(caps.supports(&RigCommand::SetRit(100)));
        assert!(caps.supports(&RigCommand::SetXit(-50)));
        assert!(caps.supports(&RigCommand::SetPower(50.0)));
    }

    #[tokio::test]
    async fn tci_invalid_known_message_is_protocol_error() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Text("vfo:not_a_num,0,14074000;".into()))
                .await
                .expect("send invalid");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let res = backend.poll().await;
        assert!(matches!(res, Err(RigError::Protocol { .. })));

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_unknown_message_follows_contract() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Text(
                "unknown_telemetry:123,456;vfo:0,0,14074000;".into(),
            ))
            .await
            .expect("send unknown and vfo");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 14_074_000);

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_poll_256_messages_boundary() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            use std::fmt::Write;
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            // Wysyłamy 260 instrukcji w jednej ramce
            let mut batch = String::new();
            for i in 1..=260 {
                let _ = writeln!(batch, "vfo:0,0,{i};");
            }
            ws.send(Message::Text(batch.into()))
                .await
                .expect("send 260 batch");
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(500));
        backend.connect().await.expect("connect");

        // Pierwszy poll powinien przetworzyć dokładnie 256 komunikatów (częstotliwość dojdzie do 256)
        let state1 = backend.poll().await.expect("first poll");
        assert_eq!(state1.frequency_hz, 256);

        // Drugi poll powinien przetworzyć pozostałe 4 komunikaty (częstotliwość dojdzie do 260)
        let state2 = backend.poll().await.expect("second poll");
        assert_eq!(state2.frequency_hz, 260);

        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ptt_on_requires_remote_confirmation() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:0,true;".into()))
                    .await
                    .expect("confirm ptt on");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on confirmed");
        let state = backend.poll().await.expect("poll");
        assert!(state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ptt_on_timeout_never_enters_tx_owned() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
            }
            if let Some(Ok(Message::Text(abort_cmd))) = ws.next().await {
                assert_eq!(abort_cmd, "trx:0,false;");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(150));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        let state = backend.poll().await.expect("poll");
        assert!(!state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ptt_on_rejection_never_enters_tx_owned() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:0,false;".into()))
                    .await
                    .expect("send rejection");
            }
            if let Some(Ok(Message::Text(abort_cmd))) = ws.next().await {
                assert_eq!(abort_cmd, "trx:0,false;");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Protocol { .. })));
        let state = backend.poll().await.expect("poll");
        assert!(!state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ptt_confirmation_for_wrong_vfo_is_ignored() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:1,true;".into()))
                    .await
                    .expect("send wrong receiver confirmation");
            }
            if let Some(Ok(Message::Text(abort_cmd))) = ws.next().await {
                assert_eq!(abort_cmd, "trx:0,false;");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(150));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        let state = backend.poll().await.expect("poll");
        assert!(!state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_stale_tx_event_does_not_confirm_new_request() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            ws.send(Message::Text("trx:0,true;".into()))
                .await
                .expect("send stale trx");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
            }
            if let Some(Ok(Message::Text(abort_cmd))) = ws.next().await {
                assert_eq!(abort_cmd, "trx:0,false;");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(150));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        let state = backend.poll().await.expect("poll");
        assert!(!state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_late_tx_confirmation_after_timeout_is_ignored() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
            }
            if let Some(Ok(Message::Text(abort_cmd))) = ws.next().await {
                assert_eq!(abort_cmd, "trx:0,false;");
                ws.send(Message::Text("trx:0,true;".into()))
                    .await
                    .expect("send late trx");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(150));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        let state = backend.poll().await.expect("poll");
        assert!(!state.ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_disconnect_during_tx_confirmation_fails_safe() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                let _ = ws.close(None).await;
            }
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err());
        assert!(!backend.is_connected());
        assert_eq!(backend.poll().await, Err(RigError::NotConnected));
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_ptt_off_requires_remote_confirmation() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:0,true;".into()))
                    .await
                    .expect("confirm ptt on");
            }
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,false;");
                ws.send(Message::Text("trx:0,false;".into()))
                    .await
                    .expect("confirm ptt off");
            }
            let _ = ws.next().await;
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.poll().await.expect("poll").ptt);

        backend
            .execute(&RigCommand::SetPtt(false))
            .await
            .expect("ptt off");
        assert!(!backend.poll().await.expect("poll").ptt);
        backend.disconnect().await;
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_drop_sends_best_effort_ptt_off() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:0,true;".into()))
                    .await
                    .expect("confirm ptt on");
            }
            if let Some(Ok(Message::Text(drop_cmd))) = ws.next().await {
                assert_eq!(drop_cmd, "trx:0,false;");
            }
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.poll().await.expect("poll").ptt);
        drop(backend);
        server_handle.await.expect("server completed");
    }

    #[tokio::test]
    async fn tci_reconnect_starts_without_tx_ownership() {
        let (port, server_handle) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready");
            if let Some(Ok(Message::Text(cmd))) = ws.next().await {
                assert_eq!(cmd, "trx:0,true;");
                ws.send(Message::Text("trx:0,true;".into()))
                    .await
                    .expect("confirm ptt on");
            }
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Close(_)) {
                    break;
                }
            }
        })
        .await;

        let mut backend = TciBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.poll().await.expect("poll").ptt);

        backend.disconnect().await;
        assert!(!backend.state.ptt);
        server_handle.await.expect("first session completed");

        let (port2, server_handle2) = spawn_mock_tci_server(|mut ws| async move {
            ws.send(Message::Text("ready;".into()))
                .await
                .expect("send ready 2");
            let _ = ws.next().await;
        })
        .await;

        let mut backend2 = TciBackend::with_timeout("127.0.0.1", port2, Duration::from_millis(300));
        backend2.connect().await.expect("connect 2");
        assert!(backend2.is_connected());
        assert!(!backend2.poll().await.expect("poll").ptt);
        backend2.disconnect().await;
        server_handle2.await.expect("second session completed");
    }

    // ---- `10B.1g` (`F-HIGH-02`): przerwane i niepotwierdzone PTT.

    /// Ramki odebrane przez atrapę serwera TCI: numer połączenia i tekst.
    type TciLog = std::sync::Arc<std::sync::Mutex<Vec<(usize, String)>>>;

    /// Serwer TCI na wiele połączeń. `reply` dostaje numer połączenia i polecenie; `None` to
    /// brak odpowiedzi, a pusty tekst zamyka połączenie.
    async fn spawn_tci_server(
        reply: impl Fn(usize, &str) -> Option<&'static str> + Send + 'static,
    ) -> (u16, TciLog) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = TciLog::default();
        let shared = std::sync::Arc::clone(&log);
        tokio::spawn(async move {
            let mut connection = 0;
            while let Ok((tcp, _)) = listener.accept().await {
                let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                    continue;
                };
                let _ = ws.send(Message::Text("ready;".into())).await;
                while let Some(Ok(message)) = ws.next().await {
                    let Message::Text(text) = message else {
                        break;
                    };
                    shared.lock().unwrap().push((connection, text.to_string()));
                    match reply(connection, &text) {
                        Some("") => break,
                        Some(text) => {
                            let _ = ws.send(Message::Text(text.into())).await;
                        }
                        None => {}
                    }
                }
                connection += 1;
            }
        });
        (port, log)
    }

    fn ptt_frames(log: &TciLog) -> Vec<(usize, String)> {
        log.lock().unwrap().clone()
    }

    async fn tci_session(port: u16, timeout_ms: u64) -> TciBackend {
        let timeout = Duration::from_millis(timeout_ms);
        let mut backend = TciBackend::with_timeout("127.0.0.1", port, timeout);
        backend.connect().await.expect("connect");
        backend
    }

    /// PTT ON przerwane przez wywołującego: gniazdo zostaje, więc PTT OFF i rozłączenie
    /// zwalniają nadajnik.
    #[tokio::test]
    async fn f_high_02_release_works_after_an_interrupted_ptt_on() {
        for disconnect in [false, true] {
            let (port, log) =
                spawn_tci_server(|_, cmd| (cmd == "trx:0,false;").then_some("trx:0,false;")).await;
            let mut backend = tci_session(port, 1000).await;
            let on = RigCommand::SetPtt(true);
            let interrupted = tokio::time::timeout(Duration::from_millis(80), backend.execute(&on));
            assert!(interrupted.await.is_err(), "the caller must give up first");
            if disconnect {
                backend.disconnect().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            } else {
                backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
                assert!(!backend.poll().await.unwrap().ptt);
                assert!(backend.ptt_reading_fresh());
            }
            assert_eq!(
                ptt_frames(&log),
                [
                    (0, "trx:0,true;".to_string()),
                    (0, "trx:0,false;".to_string())
                ],
                "disconnect: {disconnect}"
            );
        }
    }

    /// `v1.6.0` 7A: spóźnione `false` sprzed polecenia, sklejone z odpowiedzią albo wysłane
    /// przed nią, nie kończy wymiany. Obowiązuje ostatni stan.
    #[tokio::test]
    async fn v160_7a_a_late_receive_state_does_not_end_ptt_on() {
        let (port, log) =
            spawn_tci_server(|_, cmd| (cmd == "trx:0,true;").then_some("trx:0,false;trx:0,true;"))
                .await;
        let mut backend = tci_session(port, 1000).await;
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        assert!(backend.poll().await.unwrap().ptt && backend.ptt_reading_fresh());
        assert_eq!(ptt_frames(&log), [(0, "trx:0,true;".to_string())]);
    }

    /// `v1.6.0` 7A: serwer, który na ON odpowiada tylko „odbiór”, dostaje `trx:…,false;`, a odczyt
    /// sprzed tego OFF nie jest świeżym dowodem odbioru.
    #[tokio::test]
    async fn v160_7a_a_refused_ptt_on_is_followed_by_off_and_proves_nothing() {
        let (port, log) =
            spawn_tci_server(|_, cmd| (cmd == "trx:0,true;").then_some("trx:0,false;")).await;
        let mut backend = tci_session(port, 150).await;
        let on = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(on.is_err(), "{on:?}");
        assert!(!backend.ptt_reading_fresh());
        backend.poll().await.unwrap();
        assert!(!backend.ptt_reading_fresh(), "no new frame has come");
        let sent = ptt_frames(&log);
        let count = |frame: &str| sent.iter().filter(|(_, sent)| sent == frame).count();
        assert_eq!((count("trx:0,true;"), count("trx:0,false;")), (1, 1));
    }

    /// Niepotwierdzone PTT OFF nie udaje odbioru: stan zostaje TX, odczyt nie jest świeży,
    /// a rozłączenie ponawia zwolnienie.
    #[tokio::test]
    async fn f_high_02_unconfirmed_ptt_off_keeps_the_transmit_state() {
        let (port, log) =
            spawn_tci_server(|_, cmd| (cmd == "trx:0,true;").then_some("trx:0,true;")).await;
        let mut backend = tci_session(port, 150).await;
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        assert!(backend.poll().await.unwrap().ptt);
        assert!(backend.ptt_reading_fresh(), "the confirmation frame");

        let off = backend.execute(&RigCommand::SetPtt(false)).await;
        assert!(matches!(off, Err(RigError::Timeout { .. })), "{off:?}");
        assert!(backend.poll().await.unwrap().ptt);
        assert!(!backend.ptt_reading_fresh());

        backend.disconnect().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let released = ptt_frames(&log);
        assert_eq!(
            released.iter().filter(|(_, f)| f == "trx:0,false;").count(),
            2
        );
    }

    /// Połączenie zerwane w trakcie nadawania: PTT OFF i rozłączenie łączą się ponownie.
    /// PTT ON nigdy nie łączy się samo.
    #[tokio::test]
    async fn f_high_02_release_reconnects_when_the_socket_is_gone() {
        for disconnect in [false, true] {
            let (port, log) = spawn_tci_server(|connection, cmd| match (connection, cmd) {
                (0, _) => Some(""),
                (_, "trx:0,false;") => Some("trx:0,false;"),
                _ => None,
            })
            .await;
            let mut backend = tci_session(port, 400).await;
            assert!(backend.execute(&RigCommand::SetPtt(true)).await.is_err());
            assert!(!backend.is_connected());
            assert_eq!(
                backend.execute(&RigCommand::SetPtt(true)).await,
                Err(RigError::NotConnected)
            );
            if disconnect {
                backend.disconnect().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            } else {
                backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
            }
            assert_eq!(
                ptt_frames(&log),
                [
                    (0, "trx:0,true;".to_string()),
                    (1, "trx:0,false;".to_string())
                ],
                "disconnect: {disconnect}"
            );
        }
    }

    /// Świeży odczyt PTT daje tylko ramka `trx` własnego odbiornika.
    #[tokio::test]
    async fn f_high_02_only_a_trx_frame_is_a_fresh_ptt_reading() {
        let (port, _log) = spawn_tci_server(|_, cmd| match cmd {
            "vfo:0,0,7000000;" => Some("vfo:0,0,7000000;trx:1,true;"),
            "vfo:0,0,7010000;" => Some("trx:0,true;"),
            "vfo:0,0,7020000;" => Some("trx:0,false;"),
            _ => None,
        })
        .await;
        let mut backend = tci_session(port, 300).await;
        backend.poll().await.unwrap();
        assert!(!backend.ptt_reading_fresh(), "no PTT frame yet");
        for (hz, fresh, ptt) in [
            (7_000_000, false, false),
            (7_010_000, true, true),
            (7_020_000, true, false),
        ] {
            backend
                .execute(&RigCommand::SetFrequency(hz))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(backend.poll().await.unwrap().ptt, ptt, "{hz}");
            assert_eq!(backend.ptt_reading_fresh(), fresh, "{hz}");
            assert_eq!(backend.poll().await.unwrap().ptt, ptt, "{hz}: cached");
            assert!(!backend.ptt_reading_fresh(), "{hz}: cached");
        }
    }
}
