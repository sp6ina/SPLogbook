// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dwukierunkowa współpraca z WSJT-X / JTDX (STAGE-V140-S8): nasłuch na porcie z ustawień,
//! okno dekodów, odpowiedź na CQ i kolorowanie znaków w oknie Band Activity.

use super::SpLogApp;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::spot_need::SpotNeed;
use crate::digital::program_tuning::Tuning;
use crate::digital::wsjtx::{
    self, MAX_HIGHLIGHTS, WsjtxDecode, WsjtxMark, WsjtxMessage, WsjtxOutgoing, WsjtxProgram,
    WsjtxStatus,
};
use crate::digital::wsjtx_effect::{HaltWatch, ReplyOutcome, ReplyWatch};
use crate::digital::wsjtx_queue::commands;
use crate::gui::ptt_input::PttTransmitState;
use crate::gui::state::ToastSeverity;
use crate::gui::state::digital::{MAX_WSJTX_DECODES, WsjtxDecodeRow};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

impl SpLogApp {
    /// Uruchamia nasłuch według bieżących ustawień, zamykając poprzedni. Poprzednie gniazdo
    /// jest zwalniane, zanim nowe zajmie port; błąd otwarcia portu trafia do komunikatów.
    pub fn start_wsjtx_link(&mut self) {
        let previous = self.stop_wsjtx_link();
        let settings = self.config.wsjtx.clone();
        if !settings.enabled {
            return;
        }
        let (out_tx, out_rx) = commands();
        let forward = self.digital.wsjtx_tx.clone();
        let notices = self.runtime.notice_sender();
        let egui_ctx = std::sync::Arc::clone(&self.runtime.egui_ctx);
        let link = tokio::spawn(async move {
            if let Some(previous) = previous {
                let _ = tokio::time::timeout(Duration::from_secs(2), previous).await;
            }
            let socket = match wsjtx::bind_socket(&settings).await {
                Ok(socket) => socket,
                Err(e) => {
                    log::warn!("WSJT-X: {e}");
                    notices.send(
                        ToastSeverity::Error,
                        Msg::new(key::WSJTX_BIND_FAILED).arg("e", e),
                    );
                    return;
                }
            };
            let wake = move || {
                if let Ok(guard) = egui_ctx.lock()
                    && let Some(ctx) = guard.as_ref()
                {
                    ctx.request_repaint();
                }
            };
            wsjtx::run_link(socket, forward, out_rx, wake).await;
        });
        self.digital.wsjtx.out = Some(out_tx);
        self.digital.wsjtx.link = Some(link);
    }

    /// Zatrzymuje nasłuch: usuwa wyróżnienia ustawione w WSJT-X i zamyka kanał poleceń.
    /// Zwraca zadanie, które kończy się po zwolnieniu gniazda.
    pub fn stop_wsjtx_link(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let state = &mut self.digital.wsjtx;
        if let Some(out) = state.out.take() {
            let highlighted: BTreeSet<&String> = state.marks.keys().map(|(id, _)| id).collect();
            for id in highlighted {
                out.send(WsjtxOutgoing {
                    client_id: id.clone(),
                    packet: wsjtx::encode_clear_highlights(id),
                });
            }
        }
        state.marks.clear();
        for id in std::mem::take(&mut state.clients).into_keys() {
            self.digital.tuning.forget(&id);
        }
        let state = &mut self.digital.wsjtx;
        state.reply = None;
        state.halts.clear();
        state.link.take()
    }

    /// Odbiór pakietów WSJT-X / JTDX.
    pub fn poll_wsjtx(&mut self) {
        while let Some(msg) = self.digital.wsjtx_rx.try_recv() {
            self.digital.wsjtx_packets_count += 1;
            self.digital.wsjtx.last_message = Some(std::time::Instant::now());
            match msg {
                WsjtxMessage::Heartbeat { id } => {
                    self.digital
                        .wsjtx
                        .clients
                        .entry(id.clone())
                        .or_insert_with(|| WsjtxStatus {
                            id,
                            ..WsjtxStatus::default()
                        });
                }
                WsjtxMessage::Status(status) => self.apply_wsjtx_status(*status),
                WsjtxMessage::Decode(decode) => self.add_wsjtx_decode(decode),
                WsjtxMessage::Clear { id } => {
                    self.digital.wsjtx.decodes.retain(|row| row.decode.id != id);
                }
                WsjtxMessage::Close { id } => self.forget_wsjtx_client(&id),
                WsjtxMessage::QsoLogged { qso, .. } => self.handle_wsjtx_qso(*qso),
            }
        }
        self.apply_program_tuning();
        self.follow_wsjtx_commands(Instant::now());
        // Dziennik, zasady oceny i pliki krajów unieważniają znaki razem z odznakami spotów.
        self.refresh_badges();
        let epoch = self.cluster.badge_epoch;
        if std::mem::replace(&mut self.digital.wsjtx.marks_epoch, epoch) != epoch {
            self.digital.wsjtx.marks_stale = true;
        }
        if self.digital.wsjtx.marks_stale {
            self.refresh_wsjtx_marks();
        }
    }

    fn apply_wsjtx_status(&mut self, status: WsjtxStatus) {
        if !status.dx_call.is_empty() {
            self.digital.wsjtx_last_call = Some(status.dx_call.clone());
        }
        self.digital.tuning.report(
            &status.id,
            &Tuning {
                dial_hz: status.dial_freq,
                mode: status.mode.clone(),
            },
        );
        let now = Instant::now();
        if let Some(reply) = &mut self.digital.wsjtx.reply {
            reply.observe(&status, now);
        }
        for halt in &mut self.digital.wsjtx.halts {
            halt.observe(&status);
        }
        let clients = &self.digital.wsjtx.clients;
        // Po zmianie pasma albo emisji dotychczasowe oceny znaków są nieaktualne.
        if clients.get(&status.id).is_some_and(|previous| {
            band_of(previous.dial_freq) != band_of(status.dial_freq) || previous.mode != status.mode
        }) {
            self.digital.wsjtx.marks_stale = true;
        }
        self.digital.wsjtx.clients.insert(status.id.clone(), status);
    }

    fn add_wsjtx_decode(&mut self, decode: WsjtxDecode) {
        // Dekod powtórzony na prośbę (Replay) uzupełnia listę; ten sam już odebrany nic nie wnosi.
        let known = |row: &WsjtxDecodeRow| {
            let old = &row.decode;
            old.id == decode.id
                && old.time_ms == decode.time_ms
                && old.delta_freq == decode.delta_freq
                && old.message == decode.message
        };
        if !decode.is_new && self.digital.wsjtx.decodes.iter().any(known) {
            return;
        }
        let (band, mode) = self
            .digital
            .wsjtx
            .clients
            .get(&decode.id)
            .map(|status| (band_of(status.dial_freq), status.mode.clone()))
            .unwrap_or_default();
        let call = decode.sender().map(str::to_uppercase);
        let mark = match (&call, &band) {
            (Some(call), Some(band)) => self.wsjtx_mark(call, band, &mode),
            _ => WsjtxMark::Other,
        };
        if decode.cq_caller().is_some()
            && let Some(call) = &call
        {
            self.highlight_wsjtx_call(&decode.id, call, mark);
        }
        if decode.is_new && self.services.plugin_engine.has_hook("on_wsjtx_decode") {
            let dial = self
                .digital
                .wsjtx
                .clients
                .get(&decode.id)
                .map_or(0, |status| status.dial_freq);
            let freq_hz = dial.saturating_add(u64::from(decode.delta_freq));
            self.services
                .plugin_engine
                .run_on_wsjtx_decode(&crate::plugins::DecodeHookContext {
                    callsign: call.clone().unwrap_or_default(),
                    grid: decode.grid().unwrap_or_default().to_string(),
                    snr: i64::from(decode.snr),
                    freq_hz: i64::try_from(freq_hz).unwrap_or(i64::MAX),
                    message: decode.message.clone(),
                    is_cq: decode.cq_caller().is_some(),
                    mark: mark.id().to_string(),
                });
        }
        self.ingest_wsjtx_cq_spot(&decode);
        let number = self.digital.wsjtx.next_number;
        self.digital.wsjtx.next_number += 1;
        let decodes = &mut self.digital.wsjtx.decodes;
        decodes.push_front(WsjtxDecodeRow {
            number,
            decode,
            call,
            band,
            mode,
            mark,
        });
        decodes.truncate(MAX_WSJTX_DECODES);
    }

    /// Stacja wołająca CQ w nowym dekodzie WSJT-X / JTDX trafia do agregatora spotów
    /// (źródło `Wsjtx`, z własnym limitem listy), jeśli operator włączył to w ustawieniach
    /// spotów (`wsjtx_cq_spots`, domyślnie wyłączone). Dekody powtórzone (Replay), spoza
    /// eteru i bez znanej częstotliwości wybierania są pomijane.
    fn ingest_wsjtx_cq_spot(&mut self, decode: &WsjtxDecode) {
        use crate::cluster::aggregator::{SpotOrigin, SpotSource};
        if !self.config.cluster_spots.wsjtx_cq_spots || !decode.is_new || decode.off_air {
            return;
        }
        let Some(caller) = decode.cq_caller() else {
            return;
        };
        let Some(status) = self.digital.wsjtx.clients.get(&decode.id) else {
            return;
        };
        if status.dial_freq == 0 {
            return;
        }
        let freq_hz = status
            .dial_freq
            .saturating_add(u64::from(decode.delta_freq));
        let frequency_khz = freq_hz as f64 / 1000.0;
        let mode = status.mode.trim().to_ascii_uppercase();
        let comment = format!("{mode} {:+} dB {}", decode.snr, decode.message);
        let spot = crate::cluster::telnet::DxSpot {
            spotter: decode.id.clone(),
            frequency_khz,
            dx_call: caller.to_ascii_uppercase(),
            comment: comment.trim().to_string(),
            time_utc: decode.time_hhmmss().chars().take(4).collect(),
            band: crate::cluster::telnet::band_for_freq_khz(frequency_khz),
            is_ft8: matches!(mode.as_str(), "FT8" | "FT4"),
            // Dekod programu, nie zgłoszenie człowieka (filtr „HUMAN” klastra).
            is_skimmer: true,
            received_at: jiff::Timestamp::now().as_second(),
            coords: None,
            awards: crate::cluster::spot_awards::SpotAwards::default(),
            origin: SpotOrigin::new(SpotSource::Wsjtx),
            rbn: None,
        };
        let report = self.spot_report(&spot);
        if self.ingest_spot(spot).is_accepted() {
            self.alert_on_report(report, jiff::Timestamp::now().as_second());
        }
    }

    fn forget_wsjtx_client(&mut self, id: &str) {
        self.digital.tuning.forget(id);
        let state = &mut self.digital.wsjtx;
        state.clients.remove(id);
        state.halts.retain(|halt| halt.client_id != id);
        if state
            .reply
            .as_ref()
            .is_some_and(|reply| reply.client_id == id)
        {
            state.reply = None;
        }
        if state.selected.as_deref() == Some(id) {
            state.selected = None;
        }
        state.decodes.retain(|row| row.decode.id != id);
        state.marks.retain(|(client, _), _| client != id);
    }

    /// Ocena stacji względem dziennika, taka sama jak odznaka spotu. Poza pasmami amatorskimi
    /// liczą się tylko kraj i emisja.
    pub fn wsjtx_mark(&self, call: &str, band: &str, mode: &str) -> WsjtxMark {
        let mode = Some(mode.trim()).filter(|mode| !mode.is_empty());
        match self.assess_spot(call, band, mode).rating.assessment.need {
            SpotNeed::Atno => WsjtxMark::NewDxcc,
            SpotNeed::NewBand => WsjtxMark::NewBand,
            SpotNeed::NewMode => WsjtxMark::NewMode,
            SpotNeed::NewSlot => WsjtxMark::NewSlot,
            SpotNeed::Worked => WsjtxMark::WorkedBefore,
            SpotNeed::Unconfirmed => WsjtxMark::Unconfirmed,
            SpotNeed::Standard => WsjtxMark::Other,
        }
    }

    /// Wysyła wyróżnienie znaku, jeśli różni się od już ustawionego.
    fn highlight_wsjtx_call(&mut self, id: &str, call: &str, mark: WsjtxMark) {
        if !self.config.wsjtx.highlight {
            return;
        }
        let state = &mut self.digital.wsjtx;
        let Some(out) = state.out.as_ref() else {
            return;
        };
        let entry = (id.to_string(), call.to_string());
        if state.marks.get(&entry) == Some(&mark) {
            return;
        }
        let send = |packet: Vec<u8>| {
            out.send(WsjtxOutgoing {
                client_id: id.to_string(),
                packet,
            })
        };
        let Some((background, foreground)) = mark.colors() else {
            if state.marks.contains_key(&entry)
                && send(wsjtx::encode_highlight(id, call, None, None, false))
            {
                state.marks.remove(&entry);
            }
            return;
        };
        let client_marks = state.marks.keys().filter(|(c, _)| c == id).count();
        if client_marks >= MAX_HIGHLIGHTS {
            send(wsjtx::encode_clear_highlights(id));
            state.marks.retain(|(client, _), _| client != id);
        }
        // Przy pełnej kolejce znak nie jest zapamiętany, więc następny dekod spróbuje znowu.
        if send(wsjtx::encode_highlight(
            id, call, background, foreground, false,
        )) {
            state.marks.insert(entry, mark);
        }
    }

    /// Przelicza oceny dekodów po zmianie dziennika albo pasma i odnawia wyróżnienia.
    fn refresh_wsjtx_marks(&mut self) {
        self.digital.wsjtx.marks_stale = false;
        if let Some(out) = self.digital.wsjtx.out.as_ref() {
            let highlighted: BTreeSet<&String> =
                self.digital.wsjtx.marks.keys().map(|(id, _)| id).collect();
            for id in highlighted {
                out.send(WsjtxOutgoing {
                    client_id: id.clone(),
                    packet: wsjtx::encode_clear_highlights(id),
                });
            }
        }
        self.digital.wsjtx.marks.clear();

        let inputs: Vec<(Option<String>, Option<String>, String)> = self
            .digital
            .wsjtx
            .decodes
            .iter()
            .map(|row| (row.call.clone(), row.band.clone(), row.mode.clone()))
            .collect();
        let marks: Vec<WsjtxMark> = inputs
            .iter()
            .map(|(call, band, mode)| match (call, band) {
                (Some(call), Some(band)) => self.wsjtx_mark(call, band, mode),
                _ => WsjtxMark::Other,
            })
            .collect();
        let mut to_highlight = Vec::new();
        for (row, mark) in self.digital.wsjtx.decodes.iter_mut().zip(marks) {
            row.mark = mark;
            if row.decode.cq_caller().is_some()
                && let Some(call) = &row.call
            {
                to_highlight.push((row.decode.id.clone(), call.clone(), mark));
            }
        }
        let mut seen = BTreeSet::new();
        for (id, call, mark) in to_highlight {
            if seen.insert((id.clone(), call.clone())) {
                self.highlight_wsjtx_call(&id, &call, mark);
            }
        }
    }

    /// Kliknięcie „Odpowiedz” przy dekodzie o tym numerze.
    pub fn reply_to_wsjtx_decode(&mut self, number: u64) {
        let state = &self.digital.wsjtx;
        let held = state.held.iter().flatten();
        let Some(row) = held.chain(&state.decodes).find(|row| row.number == number) else {
            return;
        };
        let decode = row.decode.clone();
        self.send_wsjtx_reply(&decode);
    }

    /// Dlaczego teraz nie wolno prosić innego programu o nadawanie; `None`, gdy wolno.
    pub(crate) fn digital_tx_refusal(&self) -> Option<String> {
        let reason = match self.ptt_transmit_state() {
            PttTransmitState::Idle => return None,
            PttTransmitState::Unknown => key::DIGITAL_TX_UNKNOWN,
            PttTransmitState::Requesting
            | PttTransmitState::Owned
            | PttTransmitState::Releasing => key::DIGITAL_TX_BUSY,
        };
        Some(tr(reason, self.gui.appearance.language).to_string())
    }

    /// Jedyne miejsce, z którego wychodzi `Reply`: WSJT-X i JTDX zaczynają po nim nadawać.
    /// Wywołuje je tylko pojedyncze działanie operatora, a jedno działanie to jeden pakiet
    /// (pilnuje tego `architecture_guard`). `true`, gdy polecenie wyszło.
    pub(crate) fn send_wsjtx_reply(&mut self, decode: &WsjtxDecode) -> bool {
        let Some(call) = decode.cq_caller().map(str::to_string) else {
            return false;
        };
        let lang = self.gui.appearance.language;
        let refusal = if self.digital.wsjtx.out.is_none() {
            Some(tr(key::WSJTX_NOT_LISTENING, lang).to_string())
        } else {
            self.digital_tx_refusal()
        };
        if let Some(reason) = refusal {
            self.gui.chrome.push_status_toast(
                ToastSeverity::Warning,
                Msg::new(key::WSJTX_REPLY_REFUSED)
                    .arg("call", call)
                    .arg("reason", reason)
                    .text(lang),
            );
            return false;
        }
        let packet = wsjtx::encode_reply(decode, 0);
        let state = &mut self.digital.wsjtx;
        let sent = state.out.as_ref().is_some_and(|out| {
            out.send(WsjtxOutgoing {
                client_id: decode.id.clone(),
                packet,
            })
        });
        if sent {
            let last = state.clients.get(&decode.id);
            state.reply = Some(ReplyWatch::new(&decode.id, &call, last, Instant::now()));
        } else {
            self.gui.chrome.push_status_toast(
                ToastSeverity::Error,
                Msg::new(key::WSJTX_COMMAND_NOT_SENT).text(lang),
            );
        }
        sent
    }

    /// Zatrzymuje nadawanie w wybranej instancji albo we wszystkich: od razu albo, gdy `finish`,
    /// po trwającym komunikacie. Nie zależy od żadnego ustawienia ani od stanu radia.
    pub fn halt_wsjtx(&mut self, id: Option<&str>, finish: bool) {
        let lang = self.gui.appearance.language;
        let state = &mut self.digital.wsjtx;
        let targets: Vec<String> = match id {
            Some(id) => vec![id.to_string()],
            None => state.clients.keys().cloned().collect(),
        };
        let out = state.out.as_ref().filter(|_| !targets.is_empty());
        let Some(out) = out else {
            self.gui.chrome.push_status_toast(
                ToastSeverity::Warning,
                Msg::new(key::WSJTX_HALT_NOBODY).text(lang),
            );
            return;
        };
        let mut failed = false;
        for id in targets {
            let sent = out.send(WsjtxOutgoing {
                client_id: id.clone(),
                packet: wsjtx::encode_halt_tx(&id, finish),
            });
            failed |= !sent;
            state.halts.retain(|halt| halt.client_id != id);
            let last = state.clients.get(&id);
            let watch = HaltWatch::new(&id, finish, last, Instant::now());
            state.halts.push(watch);
            if state
                .reply
                .as_ref()
                .is_some_and(|reply| reply.client_id == id)
            {
                state.reply = None;
            }
        }
        if failed {
            self.gui.chrome.push_status_toast(
                ToastSeverity::Error,
                Msg::new(key::WSJTX_COMMAND_NOT_SENT).text(lang),
            );
        }
    }

    /// Zatrzymanie z palety i skrótu: wybrana instancja, a bez wyboru wszystkie.
    pub fn halt_selected_wsjtx(&mut self, finish: bool) {
        let selected = self.digital.wsjtx.selected.clone();
        self.halt_wsjtx(selected.as_deref(), finish);
    }

    /// Skutki poleceń, które właśnie stały się wiadome, trafiają do komunikatów.
    pub(crate) fn follow_wsjtx_commands(&mut self, now: Instant) {
        let lang = self.gui.appearance.language;
        let state = &mut self.digital.wsjtx;
        let mut warnings = Vec::new();
        if let Some(reply) = &mut state.reply
            && reply.tick(now).is_some()
        {
            warnings.push(reply_text(reply, lang));
        }
        state.halts.retain(|halt| match halt.result(now) {
            None => true,
            Some(stopped) => {
                if !stopped {
                    let id = &halt.client_id;
                    warnings.push(Msg::new(key::WSJTX_HALT_FAILED).arg("id", id).text(lang));
                }
                false
            }
        });
        for text in warnings {
            self.gui
                .chrome
                .push_status_toast(ToastSeverity::Warning, text);
        }
    }

    /// Zapisuje ustawienia z okna i uruchamia nasłuch od nowa.
    pub fn apply_wsjtx_settings(&mut self, settings: wsjtx::WsjtxSettings) {
        self.config.wsjtx = settings;
        self.save_station_config();
        self.start_wsjtx_link();
    }
}

/// Pasmo częstotliwości, jak na liście spotów (`OTHER` poza pasmami); `None`, dopóki instancja
/// jej nie podała.
fn band_of(freq_hz: u64) -> Option<String> {
    (freq_hz > 0).then(|| crate::cluster::telnet::band_for_freq_khz(freq_hz as f64 / 1000.0))
}

/// Skutek ostatniej odpowiedzi jednym zdaniem; gdy nic z niej nie wyszło, także co sprawdzić.
pub(crate) fn reply_text(reply: &ReplyWatch, lang: Language) -> String {
    let jtdx = WsjtxProgram::of(&reply.client_id) == WsjtxProgram::Jtdx;
    let text = match reply.outcome {
        ReplyOutcome::Waiting => key::WSJTX_REPLY_WAITING,
        ReplyOutcome::Accepted => key::WSJTX_REPLY_ACCEPTED,
        ReplyOutcome::Transmitting => key::WSJTX_REPLY_TRANSMITTING,
        ReplyOutcome::SetOnly => key::WSJTX_REPLY_SET_ONLY,
        ReplyOutcome::NoReaction if jtdx => key::WSJTX_REPLY_NO_REACTION_JTDX,
        ReplyOutcome::NoReaction => key::WSJTX_REPLY_NO_REACTION,
    };
    Msg::new(text)
        .arg("call", &reply.call)
        .arg("id", &reply.client_id)
        .text(lang)
}
