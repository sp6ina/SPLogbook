// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dwukierunkowa współpraca z WSJT-X / JTDX (STAGE-V140-S8): nasłuch na porcie z ustawień,
//! okno dekodów, odpowiedź na CQ i kolorowanie znaków w oknie Band Activity.

use super::SpLogApp;
use super::app_station_tx::DigitalProgram;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::core::spot_need::SpotNeed;
use crate::digital::js8call::Js8Qso;
use crate::digital::program_tuning::Tuning;
use crate::digital::qso_source;
use crate::digital::wsjtx::{
    self, MAX_HIGHLIGHTS, WsjtxDecode, WsjtxMark, WsjtxMessage, WsjtxOutgoing, WsjtxProgram,
    WsjtxStatus,
};
use crate::digital::wsjtx_effect::{HaltResult, HaltWatch, ReplyOutcome, ReplyWatch};
use crate::digital::wsjtx_queue::commands;
use crate::gui::foreign_qso_window::Answer;
use crate::gui::state::ToastSeverity;
use crate::gui::state::digital::{MAX_WSJTX_DECODES, WsjtxDecodeRow};
use crate::gui::state::foreign_qso::QsoProgram;
use crate::gui::state::manual_time::LiveAction;
use eframe::egui;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::{Duration, Instant};

impl SpLogApp {
    /// Uruchamia nasłuch według bieżących ustawień, zamykając poprzedni. Poprzednie gniazdo
    /// jest zwalniane, zanim nowe zajmie port; błąd otwarcia portu trafia do komunikatów.
    pub fn start_wsjtx_link(&mut self) {
        let previous = self.stop_wsjtx_link();
        self.trust_listed_sources();
        let settings = self.config.wsjtx.clone();
        if !settings.enabled {
            return;
        }
        let (out_tx, out_rx) = commands();
        let forward = self.digital.wsjtx_tx.clone();
        let trusted = self.digital.wsjtx.trusted.subscribe();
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
            wsjtx::run_link(socket, forward, out_rx, trusted, wake).await;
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
        state.heard.clear();
        // Skutku tych zatrzymań nikt już nie pozna.
        let lost = std::mem::take(&mut state.halts);
        let link = state.link.take();
        for halt in lost {
            self.warn_wsjtx_halt(&halt.client_id, key::WSJTX_HALT_UNKNOWN);
        }
        link
    }

    /// Mówi, że zatrzymanie instancji nie ma potwierdzenia; „STOP nadawania” nie powie wtedy
    /// o sukcesie.
    fn warn_wsjtx_halt(&mut self, id: &str, warning: crate::core::i18n::Key) {
        self.warn(Msg::new(warning).arg("id", id));
        self.fail_stop_watch();
    }

    /// Odbiór pakietów WSJT-X / JTDX.
    pub fn poll_wsjtx(&mut self) {
        let now = self.feeds.clock.now().unix;
        while let Some(msg) = self.digital.wsjtx_rx.try_recv() {
            self.digital.wsjtx_packets_count += 1;
            let heard_at = std::time::Instant::now();
            self.digital.wsjtx.last_message = Some(heard_at);
            if let Some(id) = msg.sender() {
                let heard = &mut self.digital.wsjtx.heard;
                heard.insert(id.to_string(), heard_at);
            }
            match msg {
                WsjtxMessage::Heartbeat { id } => {
                    self.digital
                        .wsjtx
                        .clients
                        .entry(id.clone())
                        .or_insert_with(|| WsjtxStatus {
                            id,
                            tx_unknown: true,
                            ..WsjtxStatus::default()
                        });
                }
                WsjtxMessage::Status(status) => self.apply_wsjtx_status(*status),
                WsjtxMessage::Decode(decode) => self.add_wsjtx_decode(decode, now),
                WsjtxMessage::Clear { id } => {
                    // Lista stacji zostaje: wyczyszczone okno programu nie znaczy, że umilkły.
                    self.digital.wsjtx.decodes.retain(|row| row.decode.id != id);
                }
                WsjtxMessage::Close { id } => self.forget_wsjtx_client(&id),
                WsjtxMessage::QsoLogged { id, qso, from } => self.take_wsjtx_qso(&id, *qso, from),
                WsjtxMessage::Stranger { id, address } => {
                    self.digital.foreign.heard(address, &id);
                }
            }
        }
        self.save_accepted_qsos();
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
        self.refresh_callers(now);
    }

    /// Adresy z ustawień przechodzą do nasłuchu, a QSO, które z nich czekały, do zapisu.
    fn trust_listed_sources(&mut self) {
        let (addresses, _) = qso_source::listed(&self.config.wsjtx.sources);
        self.digital.foreign.listed(&addresses);
        self.digital.wsjtx.trusted.send_replace(addresses);
    }

    fn take_wsjtx_qso(&mut self, id: &str, qso: QsoRecord, from: Option<IpAddr>) {
        match from {
            Some(address) => self.ask_about_qso(address, id, QsoProgram::Wsjtx, qso),
            None => self.handle_wsjtx_qso(qso),
        }
    }

    pub(crate) fn take_js8_qso(&mut self, logged: Js8Qso) {
        match logged.from {
            Some(address) => {
                self.ask_about_qso(address, "JS8Call", QsoProgram::Js8Call, logged.qso);
            }
            None => self.handle_js8call_qso(logged.qso),
        }
    }

    /// Przed końcem programu, po zatrzymaniu połączeń: zapisuje QSO, które już przyszły, a operator
    /// je dopuścił.
    pub(crate) fn save_last_program_qsos(&mut self) {
        while let Some(message) = self.digital.wsjtx_rx.try_recv() {
            if let WsjtxMessage::QsoLogged { id, qso, from } = message {
                self.take_wsjtx_qso(&id, *qso, from);
            }
        }
        while !self.digital.foreign.accepted.is_empty() {
            self.save_accepted_qsos();
        }
    }

    /// Pytanie o QSO z innego komputera. Program nie zamyka się, dopóki któreś czeka.
    pub(crate) fn ask_about_foreign_qsos(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.digital.foreign.is_waiting() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.digital.foreign.closing = true;
        }
        let lang = self.gui.appearance.language;
        match crate::gui::foreign_qso_window::show(ctx, &self.digital.foreign, lang) {
            Some(Answer::Source { address, accept }) => self.answer_foreign_source(address, accept),
            Some(Answer::Stay) => self.digital.foreign.closing = false,
            None => {}
        }
        if self.digital.foreign.closing && !self.digital.foreign.is_waiting() {
            self.digital.foreign.closing = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Obce QSO czeka na zgodę, chyba że adres jest już na liście.
    pub(crate) fn ask_about_qso(
        &mut self,
        address: IpAddr,
        name: &str,
        program: QsoProgram,
        qso: QsoRecord,
    ) {
        let (trusted, _) = qso_source::listed(&self.config.wsjtx.sources);
        let foreign = &mut self.digital.foreign;
        if trusted.contains(&address) {
            foreign.accepted.push_back((program, qso));
        } else if let Some(warning) = foreign.hold(address, name, program, qso) {
            self.warn(warning);
        }
    }

    /// Odpowiedź na pytanie o inny komputer; zgoda dopisuje adres do listy w ustawieniach.
    pub(crate) fn answer_foreign_source(&mut self, address: IpAddr, accept: bool) {
        self.digital.foreign.answer(address, accept);
        if !accept {
            return;
        }
        let add = |sources: &mut String| {
            if !qso_source::listed(sources).0.contains(&address) {
                let comma = if sources.trim().is_empty() { "" } else { ", " };
                *sources = format!("{}{comma}{address}", sources.trim());
            }
        };
        add(&mut self.config.wsjtx.sources);
        if let Some(draft) = &mut self.digital.wsjtx.draft {
            add(&mut draft.sources);
        }
        self.trust_listed_sources();
        self.save_station_config();
    }

    /// Zapisuje dopuszczone QSO, po kilka w klatce.
    fn save_accepted_qsos(&mut self) {
        const PER_FRAME: usize = 8;
        for _ in 0..PER_FRAME {
            match self.digital.foreign.accepted.pop_front() {
                Some((QsoProgram::Wsjtx, qso)) => self.handle_wsjtx_qso(qso),
                Some((QsoProgram::Js8Call, qso)) => self.handle_js8call_qso(qso),
                None => return,
            }
        }
        self.runtime.request_repaint();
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

    fn add_wsjtx_decode(&mut self, decode: WsjtxDecode, now: i64) {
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
            (Some(call), Some(band)) => {
                let mode = Some(mode.trim()).filter(|mode| !mode.is_empty());
                mark_of(self.station_rating(call, band, mode).assessment.need)
            }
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
        self.ingest_wsjtx_cq_spot(&decode, now);
        self.alert_on_decode(&decode, now);
        self.add_caller(&decode, band.as_deref().unwrap_or_default(), &mode, now);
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
    fn ingest_wsjtx_cq_spot(&mut self, decode: &WsjtxDecode, now: i64) {
        if !self.config.cluster_spots.wsjtx_cq_spots || !decode.is_new || decode.off_air {
            return;
        }
        let Some(caller) = decode.cq_caller() else {
            return;
        };
        let Some(spot) = self.decode_spot(decode, caller, now) else {
            return;
        };
        let report = self.spot_report(&spot);
        if self.ingest_spot(spot).is_accepted() {
            self.alert_on_report(report, now);
        }
    }

    fn forget_wsjtx_client(&mut self, id: &str) {
        self.digital.tuning.forget(id);
        let state = &mut self.digital.wsjtx;
        state.clients.remove(id);
        state.heard.remove(id);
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
        state.callers.list.retain(|row| row.client != id);
        state.marks.retain(|(client, _), _| client != id);
    }

    /// Ocena stacji względem dziennika, taka sama jak odznaka spotu. Poza pasmami amatorskimi
    /// liczą się tylko kraj i emisja.
    pub fn wsjtx_mark(&self, call: &str, band: &str, mode: &str) -> WsjtxMark {
        let mode = Some(mode.trim()).filter(|mode| !mode.is_empty());
        mark_of(self.assess_spot(call, band, mode).rating.assessment.need)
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

    /// Jedyne miejsce, z którego wychodzi `Reply`: WSJT-X i JTDX zaczynają po nim nadawać.
    /// Wywołuje je tylko pojedyncze działanie operatora, a jedno działanie to jeden pakiet
    /// (pilnuje tego `architecture_guard`). `true`, gdy polecenie wyszło.
    pub(crate) fn send_wsjtx_reply(&mut self, decode: &WsjtxDecode) -> bool {
        let Some(call) = decode.cq_caller().map(str::to_string) else {
            return false;
        };
        if self.asks_to_go_live(LiveAction::Again) {
            return false;
        }
        let lang = self.gui.appearance.language;
        let refusal = if self.digital.wsjtx.out.is_none() {
            Some(tr(key::WSJTX_NOT_LISTENING, lang).to_string())
        } else {
            self.digital_tx_refusal(&DigitalProgram::Wsjtx(decode.id.clone()))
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
        let mut unstopped = Vec::new();
        if let Some(reply) = &mut state.reply
            && reply.tick(now).is_some()
        {
            warnings.push(reply_text(reply, lang));
        }
        state.halts.retain(|halt| match halt.result(now) {
            None => true,
            Some(result) => {
                let warning = match result {
                    HaltResult::Stopped => None,
                    HaltResult::StillOn => Some(key::WSJTX_HALT_FAILED),
                    HaltResult::Unknown => Some(key::WSJTX_HALT_UNKNOWN),
                };
                unstopped.extend(warning.map(|warning| (halt.client_id.clone(), warning)));
                false
            }
        });
        for text in warnings {
            self.gui
                .chrome
                .push_status_toast(ToastSeverity::Warning, text);
        }
        for (id, warning) in unstopped {
            self.warn_wsjtx_halt(&id, warning);
        }
    }

    /// Zapisuje ustawienia z okna i uruchamia nasłuch od nowa.
    pub fn apply_wsjtx_settings(&mut self, settings: wsjtx::WsjtxSettings) {
        self.config.wsjtx = settings;
        self.save_station_config();
        self.start_wsjtx_link();
    }
}

const fn mark_of(need: SpotNeed) -> WsjtxMark {
    match need {
        SpotNeed::Atno => WsjtxMark::NewDxcc,
        SpotNeed::NewBand => WsjtxMark::NewBand,
        SpotNeed::NewMode => WsjtxMark::NewMode,
        SpotNeed::NewSlot => WsjtxMark::NewSlot,
        SpotNeed::Worked => WsjtxMark::WorkedBefore,
        SpotNeed::Unconfirmed => WsjtxMark::Unconfirmed,
        SpotNeed::Standard => WsjtxMark::Other,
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
