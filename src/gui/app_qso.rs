// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::gui::state::Difference;
use crate::media::sounds::{self, Chime};

impl SpLogApp {
    /// Buduje rekord QSO z bieżącego stanu formularza — bez znacznika czasu,
    /// bez zapisu i bez skutków ubocznych.
    ///
    /// Jedno źródło prawdy mapowania „formularz → model" (F-19): `save_qso`
    /// używa dokładnie tej funkcji, a testy weryfikują strony referencji na
    /// ścieżce produkcyjnej bez zależności od zegara ściennego.
    #[must_use]
    pub fn draft_qso_from_entry(&self) -> QsoRecord {
        let mut qso = QsoRecord::new(&self.entry.callsign, &self.entry.band, &self.entry.mode);
        qso.journal_id = Some(self.active_journal.id.clone());
        if let Some(manual) = &self.entry.manual {
            Self::fill_manual_station(manual, &mut qso);
        } else {
            if !self.config.station.gridsquare.trim().is_empty() {
                qso.my_gridsquare = Some(self.config.station.gridsquare.clone());
            }
            qso.my_antenna = self.my_antenna();
            qso.freq = self.cat.qso_frequency_mhz(&self.entry.band);
        }
        qso.rst_sent.clone_from(&self.entry.rst_sent);
        qso.rst_rcvd = self.received_rst();
        qso.name = if self.entry.name.is_empty() {
            None
        } else {
            Some(self.entry.name.clone())
        };
        qso.qth = if self.entry.qth.is_empty() {
            None
        } else {
            Some(self.entry.qth.clone())
        };
        qso.gridsquare = if self.entry.grid.is_empty() {
            None
        } else {
            Some(self.entry.grid.clone())
        };
        qso.pga_ref = if self.entry.pga.is_empty() {
            None
        } else {
            Some(self.entry.pga.clone())
        };
        qso.comment = if self.entry.comment.is_empty() {
            None
        } else {
            Some(self.entry.comment.clone())
        };
        qso.iota = if self.entry.iota.is_empty() {
            None
        } else {
            Some(self.entry.iota.clone())
        };
        qso.state = if self.entry.state.is_empty() {
            None
        } else {
            Some(self.entry.state.clone())
        };
        // F-19: referencje dyplomowe zapisywane są wyłącznie na własną stronę.
        // `my_*` = stacja SPLogbook (aktywacja), `sota_ref`/`pota_ref` = korespondent.
        qso.my_sota_ref = if self.entry.my_refs.sota.is_empty() {
            None
        } else {
            Some(self.entry.my_refs.sota.clone())
        };
        let parks = |text: &str| {
            let list = crate::core::award_refs::normalize_pota_list(text);
            (!list.is_empty()).then_some(list)
        };
        let area = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_uppercase());
        qso.my_pota_ref = parks(&self.entry.my_refs.pota);
        qso.my_wwff_ref = area(&self.entry.my_refs.wwff);
        qso.sota_ref = if self.entry.sota.is_empty() {
            None
        } else {
            Some(self.entry.sota.clone())
        };
        qso.pota_ref = parks(&self.entry.pota);
        qso.wwff_ref = area(&self.entry.wwff);
        qso.qsl_via = if self.entry.qsl_manager.is_empty() {
            None
        } else {
            Some(self.entry.qsl_manager.clone())
        };
        qso.qsl_manager.clone_from(&qso.qsl_via);
        crate::gui::programme_fields::write(&self.entry.programmes, &mut qso);
        qso
    }

    /// Raport odebrany z formularza; na CW `5NN` to `599`.
    pub(crate) fn received_rst(&self) -> String {
        let typed = &self.entry.rst_rcvd;
        let cut = crate::core::cut_numbers::used_in(&self.entry.mode)
            .then(|| crate::core::cut_numbers::report(typed));
        cut.flatten().unwrap_or_else(|| typed.clone())
    }

    /// Katalog nagrań łączności obok aktywnej bazy danych.
    pub(crate) fn recordings_dir(&self) -> std::path::PathBuf {
        self.paths.active_db_path.parent().map_or_else(
            || std::path::PathBuf::from("recordings"),
            |p| p.join("recordings"),
        )
    }

    /// Katalog nagrań Voice Keyera w katalogu danych użytkownika, obok bazy (ADR-25), a nie
    /// względem katalogu roboczego, który w pakietach bywa tylko do odczytu (`10B.1h`, `F-MED-15`).
    pub(crate) fn voice_keyer_recordings_dir(&self) -> std::path::PathBuf {
        crate::media::voice_keyer::recordings_dir_in(&self.recordings_dir())
    }

    /// Mówi operatorowi, co się stało z nagraniem.
    pub(crate) fn report_recorder_error(
        &mut self,
        error: &crate::media::audio_recorder::AudioRecorderError,
    ) {
        use crate::media::audio_recorder::{AudioRecorderError as E, RecordingOwner};
        let lang = self.gui.appearance.language;
        let text = match error {
            E::Busy(RecordingOwner::Qso) => tr(key::RECORDING_BUSY_QSO, lang).to_string(),
            E::Busy(RecordingOwner::VoiceKeyer) => tr(key::RECORDING_BUSY_KEYER, lang).to_string(),
            E::Ended { kept: None } => tr(key::RECORDING_ENDED, lang).to_string(),
            E::Ended { kept: Some(path) } => Msg::new(key::RECORDING_ENDED_KEPT)
                .arg("path", path.display())
                .text(lang),
            other => other.to_string(),
        };
        let severity = crate::gui::state::ToastSeverity::Error;
        self.gui.chrome.push_status_toast(severity, text);
    }

    /// Nagranie, które przerwało się samo, przestaje być pokazywane jako trwające.
    pub(crate) fn poll_recording(&mut self, ctx: &egui::Context) {
        use crate::media::audio_recorder::AudioRecorder;
        if !AudioRecorder::is_recording() {
            return;
        }
        if let Some((owner, error)) = AudioRecorder::take_ended() {
            self.recording_ended(owner, &error);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    pub(crate) fn recording_ended(
        &mut self,
        owner: crate::media::audio_recorder::RecordingOwner,
        error: &crate::media::audio_recorder::AudioRecorderError,
    ) {
        if owner == crate::media::audio_recorder::RecordingOwner::VoiceKeyer {
            self.voice_keyer.recording = None;
        }
        self.report_recorder_error(error);
    }

    /// Nagrania, które zostały po awarii programu, wracają do katalogu nagrań.
    pub(crate) fn recover_recordings(&self) {
        let (dir, notices) = (self.recordings_dir(), self.runtime.notice_sender());
        std::thread::spawn(move || {
            use crate::media::audio_recorder::AudioRecorder;
            AudioRecorder::recover_unfinished(&dir, |found| {
                let msg = Msg::new(key::RECORDING_RECOVERED)
                    .arg("count", found.len())
                    .arg("folder", dir.display());
                notices.send(crate::gui::state::ToastSeverity::Warning, msg);
            });
        });
    }

    pub fn save_qso(&mut self) {
        use crate::media::audio_recorder::{AudioRecorder, RecordingOwner::Qso};
        self.save_qso_recorded(|path| {
            AudioRecorder::is_recording_of(Qso).then(|| AudioRecorder::stop_and_save(Qso, path))
        });
    }

    /// `finish_recording` kończy trwające nagranie i zapisuje je pod podaną ścieżką; `None` — nic
    /// nie jest nagrywane.
    pub(crate) fn save_qso_recorded(
        &mut self,
        finish_recording: impl FnOnce(
            &std::path::Path,
        ) -> Option<
            Result<std::path::PathBuf, crate::media::audio_recorder::AudioRecorderError>,
        >,
    ) {
        if self.entry.callsign.trim().is_empty() {
            let msg = Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN).text(self.gui.appearance.language);
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Error, msg);
            return;
        }
        if self.refuse_command_as_callsign() {
            return;
        }

        let stamp = match self.manual_stamp().transpose() {
            Ok(stamp) => stamp,
            Err(reason) => return self.refuse_manual_qso(reason),
        };
        let now = jiff::Timestamp::now();
        let (date_str, time_str) = stamp.map_or_else(
            || {
                (
                    now.strftime("%Y%m%d").to_string(),
                    now.strftime("%H%M").to_string(),
                )
            },
            |stamp| (stamp.start.adif_date(), stamp.start.adif_time()),
        );

        let mut qso = self.draft_qso_from_entry();
        qso.qso_date.clone_from(&date_str);
        qso.time_on.clone_from(&time_str);

        if let Some(end) = stamp.and_then(|stamp| stamp.end) {
            qso.time_off = Some(end.adif_time());
            let date = end.adif_date();
            if date != qso.qso_date {
                qso.extra_fields.push(("QSO_DATE_OFF".to_string(), date));
            }
        }
        // Zaległe QSO wchodzi do trwającej sesji tylko na życzenie operatora.
        let in_contest = match self.manual_contest(&qso) {
            Ok(wanted) => stamp.is_none() || wanted,
            Err(reason) => return self.refuse_manual_qso(reason),
        };

        // Sprawdzenie czy nagrywano audio łączności (Audio Memo) — zapis obok aktywnej bazy
        // danych. Nagranie dotyczy bieżącej łączności, więc przy zaległym QSO trwa dalej.
        // Odrzucony zapis zostawia je w formularzu dla następnej próby.
        if stamp.is_none() {
            let rec_dir = self.recordings_dir();
            let clean_call = self.entry.callsign.trim().to_uppercase().replace('/', "_");
            let name = format!("QSO_{clean_call}_{date_str}_{time_str}");
            let path = crate::media::audio_recorder::AudioRecorder::free_path(
                &rec_dir,
                &name,
                std::path::Path::exists,
            );
            match finish_recording(&path) {
                Some(Ok(saved)) => self.entry.lookup.unsaved_audio = Some(saved),
                Some(Err(e)) => {
                    log::warn!("QSO audio was not saved: {e}");
                    self.report_recorder_error(&e);
                }
                None => {}
            }
            let audio = self.entry.lookup.unsaved_audio.as_ref();
            qso.audio_file = audio.map(|path| path.to_string_lossy().to_string());
        }

        // W trakcie sesji zawodów także QSO z głównego formularza należą do zawodów.
        let uses_serial = in_contest && self.tag_contest_qso(&mut qso);

        let origin = if stamp.is_some() {
            QsoOrigin::PaperLog
        } else {
            QsoOrigin::Form
        };
        let outcome = match self.ingest_qso(qso, origin) {
            Ok(outcome) => outcome,
            Err(e) => {
                let lang = self.gui.appearance.language;
                // Błędy walidacji/zapisu to `Error`, duplikat to `Warning`.
                let (severity, msg) = match e {
                    IngestError::EmptyCallsign => (
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN).text(lang),
                    ),
                    IngestError::Invalid(issue) => (
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::MSG_QSO_NOT_SAVED)
                            .arg("reason", issue.msg().text(lang))
                            .text(lang),
                    ),
                    IngestError::Duplicate => (
                        crate::gui::state::ToastSeverity::Warning,
                        Msg::new(key::MSG_QSO_DUPLICATE).text(lang),
                    ),
                    IngestError::Storage(err) => (
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::MSG_QSO_SAVE_FAILED)
                            .arg("error", err)
                            .text(lang),
                    ),
                };
                self.gui.chrome.push_status_toast(severity, msg);
                return;
            }
        };

        // Pkt 14 (`10B.1b`): odznaki klastra unieważnia nałożenie delty zapisu
        // (`apply_stored_qso` → `drain_log_deltas`), bez drugiego czyszczenia w tej klatce.
        self.apply_post_effects(&outcome);
        if uses_serial {
            self.use_serial(&outcome.qso.band);
        }

        let success_msg = Msg::new(key::MSG_QSO_SAVED)
            .arg("callsign", &outcome.qso.callsign)
            .arg("band", &outcome.qso.band)
            .arg("mode", &outcome.qso.mode)
            .text(self.gui.appearance.language);
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Success, success_msg);
        // Ostrzeżenia to osobne toasty `Warning`, a nie doklejka do komunikatu sukcesu.
        for warning in &outcome.warnings {
            let text = warning.msg().text(self.gui.appearance.language);
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Warning, text);
        }
        self.entry.focus_callsign_requested = true;
        self.remember_saved_moment(stamp, &outcome.qso);

        self.clear_qso_form();
        self.apply_stored_qso(&outcome.qso);
    }

    /// Wykonuje centralne efekty uboczne po pomyślnym zapisie QSO w potoku `core::ingest` (PIPE-4B.3).
    ///
    /// Każdy efekt jest wykonywany tylko wtedy, gdy flaga w `outcome.effects` ma wartość `true`.
    pub fn apply_post_effects(&mut self, outcome: &IngestOutcome) {
        let qso = &outcome.qso;
        let effects = &outcome.effects;
        if matches!(outcome.origin, QsoOrigin::Form | QsoOrigin::Contest) {
            let hz = qso.freq.map(|mhz| (mhz * 1_000_000.0).round() as u64);
            self.entry.lookup.last_saved = Some((qso.callsign.clone(), hz));
        }

        self.remember_contest_exchange(qso);

        // 1. Dźwięki i alerty (alert_sound)
        if effects.alert_sound && self.config.notifications.qso_saved_sound {
            let status = &outcome.award_status;
            sounds::play(if status.is_new_dxcc {
                Chime::NewDxcc
            } else if status.is_new_iota {
                Chime::NewIota
            } else if status.is_worked_b4 {
                Chime::Duplicate
            } else {
                Chime::QsoSaved
            });
        }

        // 2. Weryfikacja prognozy propagacyjnej (propagation_observation)
        if effects.propagation_observation {
            self.solar.propagation_history.record_observation(
                &qso.band,
                crate::core::propagation_history::ObservedOutcome::ConfirmedOpen,
            );
        }

        // 3. Hook pluginów użytkownika (plugin_hook)
        if effects.plugin_hook {
            self.show_saved_qso_to_plugins(outcome);
            self.services
                .plugin_engine
                .run_on_qso_logged(&crate::plugins::QsoHookContext {
                    callsign: qso.callsign.clone(),
                    band: qso.band.clone(),
                    mode: qso.mode.clone(),
                    freq_mhz: qso.freq.unwrap_or(0.0),
                    is_atno: outcome.award_status.is_new_dxcc,
                });
        }

        // 4. Wysyłka do serwisów: pozycje kolejki zapisał `QsoIngestor` w transakcji QSO.

        // 5. PSK Reporter: tylko za zgodą operatora (psk_report)
        if effects.psk_report {
            self.report_qso_to_psk(qso, outcome.origin);
        }

        // 6. Rozgłaszanie w sieci lokalnej Multi-Op LAN (broadcast_lan)
        if effects.broadcast_lan
            && let Some(ref srv) = self.sync_ui.service
        {
            srv.broadcast(qso);
        }

        // 7. Emisja zdarzenia w formacie N1MM Logger+ UDP broadcast (broadcast_n1mm)
        if effects.broadcast_n1mm && self.config.n1mm_broadcast_enabled {
            let host = self.config.n1mm_broadcast_host.clone();
            let port = self.config.n1mm_broadcast_port;
            let my_call = self.config.station.callsign.clone();
            let xml = crate::digital::n1mm::contactinfo_xml(qso, &my_call, 1);
            tokio::spawn(async move {
                if let Err(e) = crate::digital::n1mm::send_broadcast(&host, port, &xml).await {
                    log::warn!("N1MM broadcast nieudany ({host}:{port}): {e}");
                }
            });
        }
    }

    /// Przetwarza i loguje QSO odebrane z WSJT-X (PIPE-4B.3).
    pub fn handle_wsjtx_qso(&mut self, mut qso: QsoRecord) {
        let now = jiff::Timestamp::now();
        if qso.qso_date.is_empty() {
            qso.qso_date = now.strftime("%Y%m%d").to_string();
        }
        if qso.time_on.is_empty() {
            qso.time_on = now.strftime("%H%M").to_string();
        }
        qso.journal_id = Some(self.active_journal.id.clone());
        // Zawody cyfrowe (np. FT8 Roundup): QSO z WSJT-X należą do trwającej sesji.
        let uses_serial = qso.contest_id.is_none() && self.tag_contest_qso(&mut qso);

        match self.ingest_qso(qso, QsoOrigin::WsjtX) {
            Ok(outcome) => {
                if uses_serial {
                    self.use_serial(&outcome.qso.band);
                }
                self.apply_post_effects(&outcome);
                if let Some(ref issue) = outcome.advisory_issue {
                    log::warn!(
                        "WSJT-X QSO advisory issue: {}",
                        issue.msg().text(self.gui.appearance.language)
                    );
                }
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    Msg::new(key::WSJTX_AUTO_SAVED)
                        .arg("call", &outcome.qso.callsign)
                        .text(self.gui.appearance.language),
                );
                self.apply_stored_qso(&outcome.qso);
            }
            // To QSO już jest w dzienniku, np. z importu albo z drugiego programu.
            Err(IngestError::Duplicate) => log::info!("WSJT-X: QSO already in the log"),
            Err(e) => {
                self.report_error(
                    Msg::new(key::WSJTX_AUTO_SAVE_ERROR)
                        .arg("e", &e)
                        .text(self.gui.appearance.language),
                );
            }
        }
    }

    /// Przetwarza i loguje QSO odebrane z JS8Call (PIPE-4B.3).
    pub fn handle_js8call_qso(&mut self, mut qso: QsoRecord) {
        qso.journal_id = Some(self.active_journal.id.clone());

        match self.ingest_qso(qso, QsoOrigin::Js8Call) {
            Ok(outcome) => {
                self.apply_post_effects(&outcome);
                if let Some(ref issue) = outcome.advisory_issue {
                    log::warn!(
                        "JS8Call QSO advisory issue: {}",
                        issue.msg().text(self.gui.appearance.language)
                    );
                }
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    crate::core::i18n::Msg::new(crate::core::i18n::key::JS8_QSO_ADDED)
                        .arg("call", &outcome.qso.callsign)
                        .text(self.gui.appearance.language),
                );
                self.apply_stored_qso(&outcome.qso);
            }
            Err(e) => {
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Error,
                    Msg::new(key::JS8CALL_AUTO_SAVE_ERROR)
                        .arg("e", &e)
                        .text(self.gui.appearance.language),
                );
            }
        }
    }

    /// Przetwarza i loguje QSO odebrane z sieci LAN Multi-Op (PIPE-4B.3, SYNC-6).
    pub fn handle_lan_qso(&mut self, qso: QsoRecord) {
        let call = qso.callsign.clone();
        match self.services.ingestor.ingest(qso, QsoOrigin::LanPeer) {
            Ok(outcome) => {
                self.apply_post_effects(&outcome);
                if let Some(ref issue) = outcome.advisory_issue {
                    log::warn!(
                        "Multi-Op LAN QSO advisory issue: {}",
                        issue.msg().text(self.gui.appearance.language)
                    );
                }
                let log_entry =
                    crate::core::i18n::Msg::new(crate::core::i18n::key::MULTI_OP_RECEIVED)
                        .arg("call", &outcome.qso.callsign)
                        .arg("band", &outcome.qso.band)
                        .arg("mode", &outcome.qso.mode)
                        .text(self.gui.appearance.language);
                self.sync_ui.push_log(log_entry);
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    format!(
                        "🌐 {}",
                        crate::core::i18n::Msg::new(crate::core::i18n::key::MULTI_OP_QSO_ADDED)
                            .arg("call", &outcome.qso.callsign)
                            .text(self.gui.appearance.language)
                    ),
                );
                self.apply_stored_qso(&outcome.qso);
            }
            Err(crate::core::ingest::IngestError::Duplicate) => {
                // Duplicate jest ignorowany bez ponownego zapisu
            }
            Err(e) => {
                log::warn!("Multi-Op LAN auto-save error: {e}");
                let lang = self.gui.appearance.language;
                let reason = match e {
                    crate::core::ingest::IngestError::Invalid(issue) => issue.msg().text(lang),
                    other => other.to_string(),
                };
                let text = Msg::new(key::MULTIOP_NOT_SAVED)
                    .arg("call", call)
                    .arg("reason", reason);
                self.warn_multi_op(text.text(lang));
            }
        }
    }

    /// Odpytuje odbiornik zdarzeń podsystemu synchronizacji Multi-Op i przetwarza je (SYNC-6).
    pub fn poll_sync_events(&mut self) {
        let mut incoming_qsos = Vec::new();
        let mut catchup_applied = 0;

        while let Ok(event) = self.sync_ui.events_rx.try_recv() {
            match event {
                crate::sync::SyncEvent::Status(status) => {
                    let peers = status.peers;
                    let state_str = match status.state {
                        crate::sync::SyncState::Starting => crate::core::i18n::tr(
                            crate::core::i18n::key::MULTI_OP_STATUS_STARTING,
                            self.gui.appearance.language,
                        )
                        .to_string(),
                        crate::sync::SyncState::Listening => {
                            Msg::new(key::MULTI_OP_STATUS_LISTENING)
                                .arg("peers", peers)
                                .text(self.gui.appearance.language)
                        }
                        crate::sync::SyncState::Connected => {
                            tr(key::MULTI_OP_STATUS_CONNECTED, self.gui.appearance.language)
                                .to_string()
                        }
                        crate::sync::SyncState::Reconnecting => tr(
                            key::MULTI_OP_STATUS_RECONNECTING,
                            self.gui.appearance.language,
                        )
                        .to_string(),
                        crate::sync::SyncState::Failed => {
                            tr(key::MULTI_OP_STATUS_FAILED, self.gui.appearance.language)
                                .to_string()
                        }
                    };
                    self.sync_ui.status = state_str;
                }
                crate::sync::SyncEvent::IncomingQso(qso) => {
                    incoming_qsos.push(*qso);
                }
                crate::sync::SyncEvent::CatchUpApplied { inserted } => {
                    if inserted > 0 {
                        catchup_applied += inserted;
                        let msg = Msg::new(key::MULTI_OP_BACKWARD_SYNC)
                            .arg("inserted", inserted)
                            .text(self.gui.appearance.language);
                        self.sync_ui.push_log(msg);
                    }
                }
                crate::sync::SyncEvent::CatchUpDoubts { similar, rejected } => {
                    for (text, count) in [
                        (key::MULTIOP_SIMILAR, similar),
                        (key::MULTIOP_REJECTED, rejected),
                    ] {
                        if count > 0 {
                            let text = Msg::new(text).arg("count", count);
                            self.warn_multi_op(text.text(self.gui.appearance.language));
                        }
                    }
                }
                crate::sync::SyncEvent::Held { station, items } => {
                    let found = items.into_iter().map(Difference::Held).collect();
                    self.note_differences(&station, found);
                }
                crate::sync::SyncEvent::Proposed { station, items } => {
                    let found = items
                        .into_iter()
                        .map(|(id, change)| Difference::Proposed { id, change })
                        .collect();
                    self.note_differences(&station, found);
                }
                crate::sync::SyncEvent::Restored { identities, .. } => {
                    self.sync_ui.withdraw_deletions(&identities);
                }
                crate::sync::SyncEvent::SameJournal { station } => {
                    self.sync_ui.same_journal(&station);
                }
                crate::sync::SyncEvent::OtherJournal {
                    station, theirs, ..
                } => self.note_other_journal(station, theirs),
                crate::sync::SyncEvent::Log(msg) => {
                    let text = msg.text(self.gui.appearance.language);
                    self.sync_ui.push_log(text);
                }
                crate::sync::SyncEvent::Error(err) => {
                    let err_msg = err.to_string();
                    let text = crate::core::i18n::Msg::new(crate::core::i18n::key::MULTI_OP_ERROR)
                        .arg("err", &err_msg)
                        .text(self.gui.appearance.language);
                    self.sync_ui.push_log(text.clone());
                    self.gui.chrome.push_status_toast(
                        crate::gui::state::ToastSeverity::Warning,
                        format!("⚠ {text}"),
                    );
                    self.sync_ui.status = text;
                }
            }
        }

        for qso in incoming_qsos {
            self.handle_lan_qso(qso);
        }

        if catchup_applied > 0 {
            self.rebuild_awards_full();
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Info,
                Msg::new(key::MULTI_OP_CATCHUP_TOAST)
                    .arg("count", catchup_applied)
                    .text(self.gui.appearance.language),
            );
        }
    }

    pub fn clear_qso_form(&mut self) {
        self.entry.clear();
    }

    /// Zwraca odległość do korespondenta sformatowaną wg wybranej jednostki (km/mi/nmi).
    pub fn active_distance_display(&self) -> String {
        crate::core::geo::distance_text(self.entry.active_distance_km, &self.config.distance_unit)
    }

    /// Prosi o fokus pola znaku i aktywuje kartę panelu QSO, jeśli jest zadokowana
    /// w zakładkach (inaczej znak trafiłby do ukrytego formularza). Gdy otwarte jest
    /// okno Contest, ustawia tylko flagę fokusu (pole znaku Contest ją odbiera).
    pub fn focus_qso_entry(&mut self) {
        self.entry.focus_callsign_requested = true;
        if self.views.panel(crate::gui::state::Tile::Contest).visible {
            return;
        }
        self.activate_tab("qso");
    }

    /// Czyści formularz QSO i natychmiast przenosi kursor/fokus na pole znaku (Wipe).
    pub fn wipe_qso_form(&mut self) {
        self.clear_qso_form();
        self.views.panel_qso.visible = true;
        self.entry.focus_callsign_requested = true;
    }

    /// Odświeża widok dziennika (O9, operacja masowa): przebudowa `LogIndex` w tle z nową
    /// generacją; filtr zaawansowany jest zdejmowany (pełny dziennik, jak dawniej).
    pub fn reload_qsos(&mut self) {
        self.forget_views_of_the_log();
        self.log.advanced = None;
        self.log.advanced_stamp += 1;
        self.log.pages.clear();
        self.request_log_load(crate::core::log_index::loader::steps::INDEX);
    }

    /// `F-MED-13`: wyniki policzone z poprzedniej zawartości dziennika przestają obowiązywać:
    /// znacznik filtra, pytanie o usunięcie, lista duplikatów i szczegóły dyplomu.
    pub(super) fn forget_views_of_the_log(&mut self) {
        self.gui.dialogs.advanced_filter_dialog.is_filtered_active = false;
        self.gui.windows.awards_detail = None;
        self.log_view.confirm_bulk_delete = false;
        self.duplicates.groups.clear();
        self.duplicates.selected_ids.clear();
        self.duplicates.status = None;
        self.duplicates.search = None;
        self.duplicates.search_again = false;
        self.duplicates.confirm_delete = false;
    }

    /// Ustawia filtr drill-down i przenosi widok do tabeli logu, aby pokazać
    /// listę QSO pasujących do klikniętej pozycji w statystykach.
    pub fn drill_down(&mut self, filter: DrillFilter) {
        self.log_view.drill_filter = Some(filter);
        self.log_view.search_query.clear();
        self.log_view.page = 0;
        self.focus_logbook();
    }

    /// Czyści aktywny filtr drill-down (wraca do pełnego widoku logu).
    pub fn clear_drill_down(&mut self) {
        self.log_view.drill_filter = None;
        self.log_view.page = 0;
    }

    /// Pokazuje panel logu i ustawia go jako aktywną zakładkę w swojej kolumnie (`F-MED-12`).
    pub fn focus_logbook(&mut self) {
        self.views.panel_log.visible = true;
        self.activate_tab("log");
    }

    /// Pokazuje dziennik i przenosi fokus klawiatury do jego tabeli.
    pub fn focus_log_table(&mut self) {
        self.focus_logbook();
        self.log_view.grid.focus_requested = true;
    }

    fn activate_tab(&mut self, tab: &str) {
        let dock = &mut self.gui.workspace.dock_state;
        if let Some(path) = dock.find_tab(&tab.to_string()) {
            let node_path = path.node_path();
            let _ = dock.set_active_tab(path);
            dock.set_focused_node_and_surface(node_path);
        }
    }

    /// Przebudowa indeksu i stanu dyplomów w tle (operacje masowe: import, QSL, zmiana
    /// dziennika); filtr zaawansowany jest zdejmowany jak przy [`Self::reload_qsos`].
    pub fn rebuild_awards_full(&mut self) {
        self.reload_qsos();
        self.request_log_load(crate::core::log_index::loader::steps::AWARDS);
    }

    /// Pokazuje zapisane QSO bez przeładowania dziennika: delta indeksu po `id` (O9). Rekordy
    /// innego dziennika nie należą do widoku. Gdy wiersza nie da się odczytać po zapisie,
    /// indeks i strona dostają zapisany (znormalizowany) rekord, nie stary (audyt MED-08).
    /// Dyplomy zmienia delta `QsoDelta` przy `COMMIT` (`AwardsSink`, `v1.5.0` #6).
    pub fn apply_stored_qso(&mut self, qso: &QsoRecord) {
        let journal_id = qso.journal_id.as_deref().unwrap_or("DEFAULT");
        if journal_id != self.active_journal.id {
            return;
        }
        let Some(id) = qso.id else {
            self.reload_qsos();
            return;
        };
        // `v1.5.0` #6c (O2): delta zapisu już doręczona — jedno nałożenie na indeks.
        self.apply_own_mutation(&[id], std::slice::from_ref(qso));
    }

    /// Odbudowuje silnik podpowiedzi SCP w tle (worker `log-load`): najpierw MASTER.SCP z
    /// katalogu bazy (H-17), potem unikalne znaki aktywnego dziennika (DATA-005). Bez limitu i
    /// alfabetycznego ucięcia (STAGE-V140-S1): SCP zna każdy znak dziennika. Znaki poprzedniego
    /// dziennika znikają.
    pub fn rebuild_scp(&mut self) {
        self.request_log_load(crate::core::log_index::loader::steps::SCP);
    }

    /// Katalog bazy danych; leżą w nim MASTER.SCP i pozostałe pobrane dane referencyjne.
    pub fn database_dir(&self) -> std::path::PathBuf {
        self.paths
            .active_db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(
                || std::path::PathBuf::from("databases"),
                std::path::Path::to_path_buf,
            )
    }

    /// Plik MASTER.SCP wczytywany przy starcie, po aktualizacji danych i w [`Self::rebuild_scp`].
    pub fn master_scp_path(&self) -> std::path::PathBuf {
        self.database_dir().join("MASTER.SCP")
    }

    /// Bezpieczne przełączenie aktywnego dziennika z pełnym unieważnieniem stanu starego dziennika (DATA-004, DATA-005)
    pub fn switch_active_journal(&mut self, journal: crate::core::database::Journal) {
        if self.switch_waits(&journal) {
            return;
        }
        // Lista niepewnych znaków jest w konfiguracji: musi być zapisana, zanim aktywny będzie inny
        // dziennik, bo po przerwaniu programu różnicy w tym dzienniku już nie widać.
        self.note_open_call();
        if self.call_is_open(&self.active_journal.id) {
            self.save_station_config();
        }
        let journal = self.store_station_and_reload(journal);
        let mut station = journal.clone();
        if let Some(call) = self.current_open_call(&journal.id) {
            station.station_callsign = call.to_string();
        }
        self.apply_journal_station(&station);
        let lang = self.gui.appearance.language;
        let journal_name = journal.shown_name(lang).to_string();
        self.active_journal = journal;
        // Inaczej po przerwaniu programu znak poprzedniego dziennika wyglądałby jak różnica w tym.
        self.save_station_config();

        // 1. Unieważnienie stanu specyficznego dla poprzedniego dziennika
        self.log_view.selected_qso_ids.clear();
        self.log_view.drill_filter = None;
        self.log_view.close_editor();
        self.log_view.history.change_journal();
        self.log_view.grid.reset();
        self.log_view.bump_revision();
        self.contest.invalidate_score();
        // Numery, które przywraca „Cofnij”, są z poprzedniego dziennika.
        if matches!(
            self.contest.undo,
            Some(crate::gui::state::contest::ContestUndo::Numbering(..))
        ) {
            self.contest.undo = None;
        }
        crate::gui::statistics::invalidate_stats_cache();
        let journal = self.sync_journal();
        self.sync_ui.change_journal(journal);

        // 2. Odbudowa stanu pochodnego ściśle dla nowego aktywnego dziennika — w tle, z nową
        //    generacją (indeks starego dziennika jest od razu odrzucany).
        self.rebuild_awards_full();
        self.rebuild_scp();

        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Info,
            Msg::new(key::PROFILE_SWITCHED_JOURNAL)
                .arg("name", &journal_name)
                .text(lang),
        );
    }

    /// Zapisuje dane stacji w opuszczanym dzienniku i zwraca świeży stan docelowego.
    ///
    /// Dziennik `DEFAULT` powstaje z pustymi danymi stacji, więc bez tego zapisu powrót do
    /// niego kasował znak, operatora i lokator. Lista w oknie dzienników może pochodzić
    /// sprzed zapisu, dlatego docelowy dziennik jest czytany z bazy. Zapis i odczyt to jedno
    /// zadanie pisarza `DbHandle` (`C-07`).
    fn store_station_and_reload(
        &mut self,
        journal: crate::core::database::Journal,
    ) -> crate::core::database::Journal {
        let leaving = self.journal_with_station();
        let changed = leaving != self.active_journal;
        let target = journal.id.clone();
        let stored = self.services.db.write_blocking(move |db| {
            if changed {
                db.update_journal_station(&leaving)?;
            }
            // Dziennik wybrany w palecie też jest aktywny po ponownym uruchomieniu.
            if let Err(e) = db.set_active_journal(&target) {
                log::warn!("the active journal: {e}");
            }
            db.get_journal(&target)
        });
        match stored {
            Ok(fresh) => fresh.unwrap_or(journal),
            Err(e) => {
                self.report_error(
                    Msg::new(key::JOURNAL_DATABASE_ERROR)
                        .arg("detail", e.to_string())
                        .text(self.gui.appearance.language),
                );
                journal
            }
        }
    }

    /// Ustawia dane stacji z dziennika. Puste pola nie kasują bieżących danych, o ile
    /// dziennik nie należy do innego znaku.
    fn apply_journal_station(&mut self, journal: &crate::core::database::Journal) {
        let station = &mut self.config.station;
        let journal_call = journal.station_callsign.trim();
        let same_station =
            journal_call.is_empty() || journal_call.eq_ignore_ascii_case(station.callsign.trim());
        let keep = |value: &str| same_station && value.trim().is_empty();

        if !keep(&journal.station_callsign) {
            station.callsign.clone_from(&journal.station_callsign);
        }
        if !keep(&journal.operator) {
            station.operator.clone_from(&journal.operator);
        }
        if !keep(&journal.my_gridsquare) {
            station.gridsquare.clone_from(&journal.my_gridsquare);
        }
        if !keep(&journal.my_pga) {
            station.pga_gmina = (!journal.my_pga.is_empty()).then(|| journal.my_pga.clone());
        }
    }

    pub fn delete_selected_qso(&mut self) {
        let mut ids: Vec<i64> = self.log_view.selected_qso_ids.iter().copied().collect();
        ids.sort_unstable();
        let Some(first) = ids.first().copied() else {
            return;
        };
        let lang = self.gui.appearance.language;
        match self.delete_qsos(&ids) {
            Ok(0) => self.log_view.selected_qso_ids.clear(),
            Ok(count) => {
                self.gui.chrome.status_message = Some(
                    Msg::new(key::MSG_QSO_DELETED_MULTIPLE)
                        .arg("count", count)
                        .text(lang),
                );
            }
            Err(e) => self.report_delete_error(first, &e.to_string()),
        }
    }

    pub fn delete_qso_by_id(&mut self, id: i64) {
        match self.delete_qsos(&[id]) {
            Ok(0) => self.report_delete_error(id, "not found"),
            Ok(_) => {
                self.gui.chrome.status_message = Some(
                    Msg::new(key::MSG_QSO_DELETED_ID)
                        .arg("id", id)
                        .text(self.gui.appearance.language),
                );
            }
            Err(e) => self.report_delete_error(id, &e.to_string()),
        }
    }

    /// Pyta o usunięcie zaznaczonych QSO; pytanie jest przy tabeli dziennika.
    pub fn ask_to_delete_selected(&mut self) {
        if !self.log_view.selected_qso_ids.is_empty() {
            self.focus_logbook();
            self.log_view.confirm_bulk_delete = true;
        }
    }

    fn report_delete_error(&mut self, id: i64, err: &str) {
        self.report_error(
            Msg::new(key::MSG_QSO_DELETE_ERROR_ID)
                .arg("id", id)
                .arg("err", err)
                .text(self.gui.appearance.language),
        );
    }
}
