// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Digital modes runtime state (WSJT-X, JS8Call, FLDigi, PSK Reporter).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::mpsc;

use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::digital::js8call::{Js8CallState, Js8Problem};
use crate::digital::program_tuning::ProgramTuning;
use crate::digital::wsjtx::{WsjtxDecode, WsjtxMark, WsjtxSettings, WsjtxStatus};
use crate::digital::wsjtx_effect::{HaltWatch, ReplyWatch};
use crate::digital::wsjtx_queue::{CommandSender, InboxReceiver, InboxSender, inbox};

/// Nazwa JS8Call w [`ProgramTuning`]; identyfikatory WSJT-X / JTDX nie zawierają `\0`.
pub const JS8CALL_SOURCE: &str = "JS8Call\0";

/// Najwięcej dekodów trzymanych w oknie (najnowsze na początku).
pub const MAX_WSJTX_DECODES: usize = 300;

/// Dekod z oceną stacji nadawcy w chwili odbioru.
#[derive(Debug, Clone)]
pub struct WsjtxDecodeRow {
    /// Numer dekodu, nadany przy odbiorze. Kliknięcie wskazuje dekod po nim, nigdy po miejscu
    /// na liście, które zmienia się z każdym nowym dekodem.
    pub number: u64,
    pub decode: WsjtxDecode,
    /// Znak nadawcy (wielkie litery), jeśli komunikat go zawiera.
    pub call: Option<String>,
    /// Pasmo i emisja instancji w chwili dekodu (z ostatniego pakietu Status).
    pub band: Option<String>,
    pub mode: String,
    pub mark: WsjtxMark,
}

/// Dwukierunkowe połączenie z WSJT-X / JTDX (STAGE-V140-S8).
#[derive(Debug, Default)]
pub struct WsjtxLinkState {
    /// Lista stacji: domyślny widok okna.
    pub callers: super::callers::CallersState,
    /// Kwadraty lokatora usłyszane od startu programu.
    pub squares: crate::digital::heard_squares::HeardSquares,
    /// Kolejka „Do zawołania”; żyje do końca pracy programu.
    pub queue: super::call_queue::QueueState,
    /// Kanał poleceń do zadania sieciowego; `None`, gdy nasłuch jest wyłączony.
    pub out: Option<CommandSender>,
    pub link: Option<tokio::task::JoinHandle<()>>,
    /// Ostatni stan każdej instancji po identyfikatorze.
    pub clients: BTreeMap<String, WsjtxStatus>,
    /// Kiedy przyszła ostatnia wiadomość od każdej instancji.
    pub heard: BTreeMap<String, std::time::Instant>,
    pub decodes: VecDeque<WsjtxDecodeRow>,
    /// Numer następnego dekodu.
    pub next_number: u64,
    /// Instancja wybrana dla poleceń zatrzymania z palety i skrótu; `None` to wszystkie.
    pub selected: Option<String>,
    /// Ostatnia odpowiedź i jej skutek.
    pub reply: Option<ReplyWatch>,
    /// Zatrzymania nadawania, których skutku jeszcze nie znamy.
    pub halts: Vec<HaltWatch>,
    /// Lista pokazana, gdy operator ją wskazuje: stoi, a nowe dekody czekają.
    pub held: Option<Vec<WsjtxDecodeRow>>,
    /// Miejsce listy na ekranie w poprzedniej klatce.
    pub area: Option<eframe::egui::Rect>,
    /// Wyróżnienia wysłane do WSJT-X: (instancja, znak) → rodzaj.
    pub marks: HashMap<(String, String), WsjtxMark>,
    /// Oceny i wyróżnienia trzeba przeliczyć.
    pub marks_stale: bool,
    /// `ClusterState::badge_epoch`, dla którego policzono oceny.
    pub marks_epoch: u64,
    /// Kiedy odezwała się którakolwiek instancja.
    pub last_message: Option<std::time::Instant>,
    pub only_cq: bool,
    /// Adresy, z których zadanie nasłuchu przyjmuje wszystkie pakiety.
    pub trusted: tokio::sync::watch::Sender<Vec<std::net::IpAddr>>,
    /// Edytowane ustawienia; trafiają do konfiguracji dopiero po zastosowaniu.
    pub draft: Option<WsjtxSettings>,
}

impl WsjtxLinkState {
    /// `true`, gdy zadanie nasłuchu działa.
    pub fn is_listening(&self) -> bool {
        self.link.as_ref().is_some_and(|link| !link.is_finished())
    }
}

/// Runtime channels and UI state for digital mode integrations.
pub struct DigitalModesState {
    pub wsjtx_tx: InboxSender,
    pub wsjtx_rx: InboxReceiver,
    pub wsjtx_packets_count: u64,
    pub wsjtx_last_call: Option<String>,
    pub wsjtx: WsjtxLinkState,
    /// QSO z innych komputerów, które czekają na zgodę operatora.
    pub foreign: super::foreign_qso::ForeignQsos,
    /// Które strojenie programów cyfrowych trafia do formularza.
    pub tuning: ProgramTuning,
    /// Okno JS8Call.
    pub js8: crate::gui::state::js8::Js8State,
    pub js8call_enabled: bool,
    pub js8call_host: String,
    pub js8call_port: u16,
    pub js8call_state: Js8CallState,
    pub js8call_state_rx: Option<mpsc::Receiver<Js8CallState>>,
    pub js8call_qso_rx: Option<mpsc::Receiver<QsoRecord>>,
    /// Wątek nasłuchu JS8Call; zatrzymanie (sygnał + `join`) przy wyłączeniu, restarcie,
    /// `on_exit` i upuszczeniu stanu (STAGE-V141 #6).
    pub js8call_listener: Option<crate::digital::js8call::Js8ListenerHandle>,
    pub fldigi_test_result: Option<String>,
    pub fldigi: super::fldigi::FldigiState,
}

impl Default for DigitalModesState {
    fn default() -> Self {
        Self::new()
    }
}

impl DigitalModesState {
    pub fn new() -> Self {
        let (wsjtx_tx, wsjtx_rx) = inbox();
        Self {
            wsjtx_tx,
            wsjtx_rx,
            wsjtx_packets_count: 0,
            wsjtx_last_call: None,
            wsjtx: WsjtxLinkState::default(),
            foreign: super::foreign_qso::ForeignQsos::default(),
            tuning: ProgramTuning::default(),
            js8: crate::gui::state::js8::Js8State::default(),
            js8call_enabled: false,
            js8call_host: "127.0.0.1".to_string(),
            js8call_port: 2442,
            js8call_state: Js8CallState::default(),
            js8call_state_rx: None,
            js8call_qso_rx: None,
            js8call_listener: None,
            fldigi_test_result: None,
            fldigi: super::fldigi::FldigiState::default(),
        }
    }

    pub fn from_config(config: &crate::core::station::AppConfig) -> Self {
        let mut state = Self::new();
        state.js8call_enabled = config.js8call_enabled;
        if !config.js8call_host.trim().is_empty() {
            state.js8call_host.clone_from(&config.js8call_host);
        }
        if config.js8call_port != 0 {
            state.js8call_port = config.js8call_port;
        }
        state
    }

    /// Stan połączenia z JS8Call jednym zdaniem; przy problemie mówi też, co z nim zrobić.
    pub fn js8call_status_text(&self, lang: Language) -> String {
        let state = &self.js8call_state;
        if !state.connected {
            return match state.problem {
                None => tr(key::JS8_CONNECTING, lang).to_string(),
                Some(Js8Problem::UnknownHost) => Msg::new(key::JS8_UNKNOWN_HOST)
                    .arg("host", self.js8call_host.trim())
                    .text(lang),
                Some(Js8Problem::Refused) => Msg::new(key::JS8_REFUSED)
                    .arg(
                        "address",
                        format!("{}:{}", self.js8call_host.trim(), self.js8call_port),
                    )
                    .text(lang),
                Some(Js8Problem::ConnectionsFull) => {
                    tr(key::JS8_CONNECTIONS_FULL, lang).to_string()
                }
                Some(Js8Problem::Closing) => tr(key::JS8_CLOSING, lang).to_string(),
            };
        }
        let missing = if state.asking {
            tr(key::JS8_ASKING, lang)
        } else {
            tr(key::JS8_UNKNOWN, lang)
        };
        let known = |value: &str| {
            if value.is_empty() {
                missing.to_string()
            } else {
                value.to_string()
            }
        };
        let freq = if state.dial_freq_hz > 0 {
            format!("{:.3} MHz", state.dial_freq_hz as f64 / 1_000_000.0)
        } else {
            missing.to_string()
        };
        Msg::new(key::JS8_CONNECTED)
            .arg("call", known(&state.callsign))
            .arg("grid", known(&state.grid))
            .arg("freq", freq)
            .arg(
                "version",
                known(state.version.as_deref().unwrap_or_default()),
            )
            .text(lang)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = DigitalModesState::default();
        assert_eq!(state.wsjtx_packets_count, 0);
        assert!(state.wsjtx_last_call.is_none());
        assert!(state.wsjtx.out.is_none() && !state.wsjtx.is_listening());
        assert!(state.wsjtx.decodes.is_empty() && state.wsjtx.marks.is_empty());
        assert!(!state.js8call_enabled);
        assert_eq!(state.js8call_host, "127.0.0.1");
        assert_eq!(state.js8call_port, 2442);
        assert!(!state.js8call_state.connected);
        assert!(state.js8call_state_rx.is_none());
        assert!(state.js8call_qso_rx.is_none());
        assert!(state.fldigi_test_result.is_none());
    }

    /// `4A`: każdy stan ma zrozumiałe zdanie, a brak odpowiedzi to „nieznane”.
    #[test]
    fn v160_4a_js8call_status_says_what_is_wrong() {
        let mut state = DigitalModesState::new();
        state.js8call_host = " radio-pc ".to_string();
        let text = |state: &DigitalModesState| state.js8call_status_text(Language::Pl);
        assert_eq!(text(&state), "Łączenie z JS8Call…");
        state.js8call_state.problem = Some(Js8Problem::UnknownHost);
        assert!(text(&state).contains("„radio-pc”"));
        state.js8call_state.problem = Some(Js8Problem::Refused);
        assert!(text(&state).contains("radio-pc:2442") && text(&state).contains("Accept TCP"));
        state.js8call_state.problem = Some(Js8Problem::ConnectionsFull);
        assert!(text(&state).contains("TCP Max Connections"));
        state.js8call_state = Js8CallState {
            connected: true,
            asking: true,
            callsign: "SP6INA".to_string(),
            ..Js8CallState::default()
        };
        assert!(text(&state).contains("SP6INA, lokator: czekam na odpowiedź"));
        state.js8call_state.asking = false;
        state.js8call_state.dial_freq_hz = 14_078_000;
        assert!(text(&state).contains("częstotliwość: 14.078 MHz, wersja: nieznane."));
    }
}
