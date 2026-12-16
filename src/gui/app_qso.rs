// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::gui::state::log_view::UndoAction;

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
        if !self.config.station.gridsquare.trim().is_empty() {
            qso.my_gridsquare = Some(self.config.station.gridsquare.clone());
        }
        if self.cat.rig_state.frequency_hz > 0 {
            qso.freq = Some(self.cat.rig_state.frequency_hz as f64 / 1_000_000.0);
        }
        qso.rst_sent.clone_from(&self.entry.rst_sent);
        qso.rst_rcvd.clone_from(&self.entry.rst_rcvd);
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
        qso.my_pota_ref = if self.entry.my_refs.pota.is_empty() {
            None
        } else {
            Some(self.entry.my_refs.pota.clone())
        };
        qso.sota_ref = if self.entry.sota.is_empty() {
            None
        } else {
            Some(self.entry.sota.clone())
        };
        qso.pota_ref = if self.entry.pota.is_empty() {
            None
        } else {
            Some(self.entry.pota.clone())
        };
        qso.qsl_via = if self.entry.qsl_manager.is_empty() {
            None
        } else {
            Some(self.entry.qsl_manager.clone())
        };
        qso.qsl_manager.clone_from(&qso.qsl_via);
        qso
    }

    pub fn save_qso(&mut self) {
        if self.entry.callsign.trim().is_empty() {
            let msg = Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN).text(self.gui.appearance.language);
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Error, msg);
            return;
        }

        let now = jiff::Timestamp::now();
        let date_str = now.strftime("%Y%m%d").to_string();
        let time_str = now.strftime("%H%M").to_string();

        let mut qso = self.draft_qso_from_entry();
        qso.qso_date.clone_from(&date_str);
        qso.time_on.clone_from(&time_str);

        // Sprawdzenie czy nagrywano audio łączności (Audio Memo) — zapis obok aktywnej bazy danych
        if crate::media::audio_recorder::AudioRecorder::is_recording() {
            let rec_dir = self.paths.active_db_path.parent().map_or_else(
                || std::path::PathBuf::from("recordings"),
                |p| p.join("recordings"),
            );
            let clean_call = self.entry.callsign.trim().to_uppercase().replace('/', "_");
            let filename = format!("QSO_{clean_call}_{date_str}_{time_str}.wav");
            let path = rec_dir.join(filename);
            if let Ok(saved) = crate::media::audio_recorder::AudioRecorder::stop_and_save(&path) {
                qso.audio_file = Some(saved.to_string_lossy().to_string());
            }
        }

        // W trakcie sesji zawodów także QSO z głównego formularza należą do zawodów.
        let uses_serial = self.tag_contest_qso(&mut qso);

        let outcome = match self.services.ingestor.ingest(qso, QsoOrigin::Form) {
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

        self.invalidate_cluster_badges();
        self.apply_post_effects(&outcome);
        if uses_serial {
            self.contest.stx += 1;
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

        self.clear_qso_form();
        self.apply_stored_qso(&outcome.qso);
    }

    /// Wykonuje centralne efekty uboczne po pomyślnym zapisie QSO w potoku `core::ingest` (PIPE-4B.3).
    ///
    /// Każdy efekt jest wykonywany tylko wtedy, gdy flaga w `outcome.effects` ma wartość `true`.
    pub fn apply_post_effects(&mut self, outcome: &IngestOutcome) {
        let qso = &outcome.qso;
        let effects = &outcome.effects;

        // 1. Dźwięki i alerty (alert_sound)
        if effects.alert_sound && self.solar.band_alert_enabled {
            if let Some(status) = &self.entry.active_award_status {
                if status.is_new_dxcc {
                    crate::media::sounds::play_new_dxcc_alert();
                } else if status.is_new_iota {
                    crate::media::sounds::play_new_iota_alert();
                } else if status.is_worked_b4 {
                    crate::media::sounds::play_duplicate_alert();
                } else {
                    crate::media::sounds::play_qso_saved_alert();
                }
            } else {
                crate::media::sounds::play_qso_saved_alert();
            }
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
            self.refresh_plugin_snapshot();
            self.services
                .plugin_engine
                .run_on_qso_logged(&crate::plugins::QsoHookContext {
                    callsign: qso.callsign.clone(),
                    band: qso.band.clone(),
                    mode: qso.mode.clone(),
                    freq_mhz: qso.freq.unwrap_or(0.0),
                    is_atno: self
                        .entry
                        .active_award_status
                        .as_ref()
                        .is_some_and(|s| s.is_new_dxcc),
                });
        }

        // 4. Kolejka uploadów chmurowych (enqueue_uploads)
        if effects.enqueue_uploads {
            let mut enqueued_any = false;
            // Automatyczny przesył na żywo do Club Log — przez wspólną kolejkę wysyłki
            if self.config.live_auto_upload_clublog
                && !self.config.clublog_callsign.is_empty()
                && !self.config.clublog_password.is_empty()
            {
                let adif_record = crate::core::adif::export_adif(
                    std::slice::from_ref(qso),
                    "SPLogbook",
                    &self.config.station.callsign,
                );
                let now = crate::cloud::scheduler::now_unix();
                let mut sched = self
                    .services
                    .upload_scheduler
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                sched.enqueue(
                    crate::cloud::scheduler::UploadService::ClubLog,
                    adif_record,
                    now,
                );
                enqueued_any = true;
            }

            // Automatyczny przesył na żywo do logbooka QRZ.com — przez wspólną kolejkę wysyłki
            if self.config.live_auto_upload_qrz && !self.config.qrz_api_key.is_empty() {
                let adif_record = crate::core::adif::export_adif(
                    std::slice::from_ref(qso),
                    "SPLogbook",
                    &self.config.station.callsign,
                );
                let now = crate::cloud::scheduler::now_unix();
                let mut sched = self
                    .services
                    .upload_scheduler
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                sched.enqueue(
                    crate::cloud::scheduler::UploadService::Qrz,
                    adif_record,
                    now,
                );
                enqueued_any = true;
            }

            // Zapis kolejki na dysk w tle, aby nie blokować wątku renderowania UI.
            if enqueued_any {
                let sched_arc = std::sync::Arc::clone(&self.services.upload_scheduler);
                std::thread::spawn(move || {
                    let sched = sched_arc
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    sched.save_to_disk();
                });
            }
        }

        // 5. Automatyczne raportowanie do PSK Reporter jest wyłączone w 1.4.0
        // (wymaga protokołu IPFIX/UDP i lokalnych dekodów, nie raportowania QSO).
        let _ = effects.psk_report;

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

        match self.services.ingestor.ingest(qso, QsoOrigin::WsjtX) {
            Ok(outcome) => {
                if uses_serial {
                    self.contest.stx += 1;
                }
                self.invalidate_cluster_badges();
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

        match self.services.ingestor.ingest(qso, QsoOrigin::Js8Call) {
            Ok(outcome) => {
                self.invalidate_cluster_badges();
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
        match self.services.ingestor.ingest(qso, QsoOrigin::LanPeer) {
            Ok(outcome) => {
                self.invalidate_cluster_badges();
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
        let km = self.entry.active_distance_km;
        match self.config.distance_unit.as_str() {
            "mi" => format!("{:.0} mi", km * 0.621_371),
            "nmi" => format!("{:.0} NM", km * 0.539_957),
            _ => format!("{km:.0} km"),
        }
    }

    /// Prosi o fokus pola znaku i aktywuje kartę panelu QSO, jeśli jest zadokowana
    /// w zakładkach (inaczej znak trafiłby do ukrytego formularza). Gdy otwarte jest
    /// okno Contest, ustawia tylko flagę fokusu (pole znaku Contest ją odbiera).
    pub fn focus_qso_entry(&mut self) {
        self.entry.focus_callsign_requested = true;
        if self.views.panel(crate::gui::state::Tile::Contest).visible {
            return;
        }
        let dock = &mut self.gui.workspace.dock_state;
        if let Some(path) = dock.find_tab(&"qso".to_string()) {
            let node_path = path.node_path();
            let _ = dock.set_active_tab(path);
            dock.set_focused_node_and_surface(node_path);
        }
    }

    /// Czyści formularz QSO i natychmiast przenosi kursor/fokus na pole znaku (Wipe).
    pub fn wipe_qso_form(&mut self) {
        self.clear_qso_form();
        self.views.panel_qso.visible = true;
        self.entry.focus_callsign_requested = true;
    }

    /// Loads the whole active journal into the log view. Numbers follow from the
    /// chronological order of the rows, so no second query is needed.
    pub fn reload_qsos(&mut self) {
        let loaded = {
            let db = self
                .services
                .log_db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            db.get_all_qsos_for_journal(&self.active_journal.id)
        };
        match loaded {
            Ok(mut rows) => {
                rows.reverse();
                self.log_view.set_journal_rows(rows);
            }
            Err(error) => {
                log::error!("Failed to load the logbook: {error}");
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Error,
                    Msg::new(key::LOG_LOAD_ERROR)
                        .arg("err", &error)
                        .text(self.gui.appearance.language),
                );
            }
        }
        // Znormalizuj indeks strony względem nowej długości bufora (F-16).
        let total = self.log_view.recent_qsos.len();
        let window = self.log_view.pagination_window(total);
        if window.was_clamped {
            log::debug!(
                "Logbook page normalized after reload: {} -> {} of {}",
                window.normalized_page,
                window.page_count,
                total
            );
        }
    }

    /// Zastępuje bufor widoku wynikiem filtra zaawansowanego i od razu
    /// normalizuje indeks strony (F-16). Dzięki temu żaden konsument stanu nie
    /// widzi nieaktualnej strony jeszcze przed następną klatką renderu.
    pub fn apply_filtered_qsos(&mut self, filtered: Vec<QsoRecord>) {
        self.log_view.set_filtered_rows(filtered);
        let total = self.log_view.recent_qsos.len();
        let _window = self.log_view.pagination_window(total);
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

    /// Pokazuje panel logu i ustawia go jako aktywną zakładkę w swojej kolumnie.
    pub fn focus_logbook(&mut self) {
        self.views.panel_log.visible = true;
    }

    /// Reloads the journal once and rebuilds the award state from the loaded rows.
    pub fn rebuild_awards_full(&mut self) {
        self.reload_qsos();
        if !self.log_view.buffer_is_filtered {
            let active_id = self.active_journal.id.clone();
            let mut awards = self
                .services
                .awards_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            awards.rebuild_for_journal(&active_id, &self.log_view.recent_qsos);
        }
        // Stan nagród się zmienił — odznaki spotów klastra są nieaktualne.
        self.invalidate_cluster_badges();
    }

    /// Drops deleted QSOs from the view and rebuilds the award state from the remaining rows.
    fn apply_removed_qsos(&mut self, ids: &[i64]) {
        if self.log_view.buffer_is_filtered {
            self.rebuild_awards_full();
            return;
        }
        self.log_view.remove_records(ids);
        let total = self.log_view.recent_qsos.len();
        let _window = self.log_view.pagination_window(total);
        {
            let active_id = self.active_journal.id.clone();
            let mut awards = self
                .services
                .awards_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            awards.rebuild_for_journal(&active_id, &self.log_view.recent_qsos);
        }
        self.invalidate_cluster_badges();
    }

    /// Shows a QSO that was just stored without reloading the journal. Rows of another
    /// journal are not part of the view; a filtered view is refreshed in full. When the row
    /// cannot be read back, the stored (normalized) record itself goes into the view, so the
    /// view — and the award rebuild from it — never keeps the old version (audyt MED-08).
    pub fn apply_stored_qso(&mut self, qso: &QsoRecord) {
        let journal_id = qso.journal_id.as_deref().unwrap_or("DEFAULT");
        if journal_id != self.active_journal.id {
            return;
        }
        let Some(id) = qso.id else {
            self.reload_qsos();
            return;
        };
        if self.log_view.buffer_is_filtered {
            self.reload_qsos();
            return;
        }
        let stored = {
            let db = self
                .services
                .log_db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            db.get_qso_by_id_scoped(id, journal_id)
        };
        match stored {
            Ok(Some(row)) => {
                self.log_view.upsert_record(row);
                let total = self.log_view.recent_qsos.len();
                let _window = self.log_view.pagination_window(total);
            }
            Ok(None) => self.reload_qsos(),
            Err(error) => {
                log::warn!(
                    "stored QSO {id} could not be read back ({error}); showing the stored record"
                );
                self.log_view.upsert_record(qso.clone());
                let total = self.log_view.recent_qsos.len();
                let _window = self.log_view.pagination_window(total);
            }
        }
    }

    /// Odbudowuje silnik podpowiedzi SCP: najpierw MASTER.SCP z katalogu bazy (H-17), potem
    /// unikalne znaki aktywnego dziennika (DATA-005). Bez limitu i alfabetycznego ucięcia
    /// (STAGE-V140-S1): SCP zna każdy znak dziennika. Znaki poprzedniego dziennika znikają.
    pub fn rebuild_scp(&mut self) {
        let journal_id = self.active_journal.id.clone();
        let master = std::fs::read(self.master_scp_path()).ok();
        if let Ok(db) = self.services.log_db.lock()
            && let Ok(calls) = db.get_all_distinct_callsigns_for_journal(&journal_id)
            && let Ok(mut scp) = self.services.scp_engine.lock()
        {
            scp.clear();
            if let Some(bytes) = master.as_deref() {
                scp.load_from_reader(bytes);
            }
            for c in calls {
                scp.insert(&c);
            }
        }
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
        let journal = self.store_station_and_reload(journal);
        self.apply_journal_station(&journal);
        let journal_name = journal.name.clone();
        self.active_journal = journal;

        // 1. Unieważnienie stanu specyficznego dla poprzedniego dziennika
        self.log_view.selected_qso_ids.clear();
        self.log_view.drill_filter = None;
        self.log_view.editing_qso = None;
        self.log_view.undo_stack.clear();
        self.log_view.redo_stack.clear();
        self.log_view.invalidate_cache();
        self.contest.cache.key = None;
        crate::gui::statistics::invalidate_stats_cache();

        // 2. Odbudowa stanu pochodnego ściśle dla nowego aktywnego dziennika
        self.rebuild_awards_full();
        self.rebuild_scp();

        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Info,
            Msg::new(key::PROFILE_SWITCHED_JOURNAL)
                .arg("name", &journal_name)
                .text(self.gui.appearance.language),
        );
    }

    /// Zapisuje dane stacji w opuszczanym dzienniku i zwraca świeży stan docelowego.
    ///
    /// Dziennik `DEFAULT` powstaje z pustymi danymi stacji, więc bez tego zapisu powrót do
    /// niego kasował znak, operatora i lokator. Lista w oknie dzienników może pochodzić
    /// sprzed zapisu, dlatego docelowy dziennik jest czytany z bazy.
    fn store_station_and_reload(
        &mut self,
        journal: crate::core::database::Journal,
    ) -> crate::core::database::Journal {
        let station = &self.config.station;
        let mut leaving = self.active_journal.clone();
        if !station.callsign.trim().is_empty() {
            leaving.station_callsign.clone_from(&station.callsign);
            leaving.operator.clone_from(&station.operator);
            leaving.my_gridsquare.clone_from(&station.gridsquare);
            leaving.my_pga = station.pga_gmina.clone().unwrap_or_default();
        }
        let db = crate::gui::journal_manager::lock_db(&self.services.log_db);
        if leaving != self.active_journal
            && let Err(e) = db.update_journal_station(&leaving)
        {
            log::warn!("Nie zapisano danych stacji dziennika {}: {e}", leaving.id);
        }
        match db.get_journal(&journal.id) {
            Ok(Some(fresh)) => fresh,
            Ok(None) => journal,
            Err(e) => {
                log::warn!("Nie odczytano dziennika {}: {e}", journal.id);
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
        let mut ids: Vec<i64> = std::mem::take(&mut self.log_view.selected_qso_ids)
            .into_iter()
            .collect();
        ids.sort_unstable();
        if ids.is_empty() {
            return;
        }
        let journal_id = self.active_journal.id.clone();
        let records: Vec<crate::core::qso::QsoRecord> = if let Ok(db) = self.services.log_db.lock()
        {
            ids.iter()
                .filter_map(|&id| db.get_qso_by_id_scoped(id, &journal_id).ok().flatten())
                .collect()
        } else {
            vec![]
        };

        if records.is_empty() {
            return;
        }

        let result = {
            let db = self
                .services
                .log_db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            db.delete_multiple_qsos_scoped(&ids, &journal_id)
        };
        match result {
            Ok(count) => {
                if self.log_view.undo_stack.len() >= 20 {
                    self.log_view.undo_stack.pop_back();
                }
                self.log_view
                    .undo_stack
                    .push_front(UndoAction::DeleteBatch {
                        journal_id,
                        qsos: records,
                    });
                self.log_view.redo_stack.clear();

                self.gui.chrome.status_message = Some(
                    Msg::new(key::MSG_QSO_DELETED_MULTIPLE)
                        .arg("count", count)
                        .text(self.gui.appearance.language),
                );
                self.apply_removed_qsos(&ids);
            }
            Err(e) => {
                self.report_error(
                    Msg::new(key::MSG_QSO_DELETE_ERROR_ID)
                        .arg("id", ids.first().copied().unwrap_or(0))
                        .arg("err", e.to_string())
                        .text(self.gui.appearance.language),
                );
                self.rebuild_awards_full();
            }
        }
    }

    pub fn delete_qso_by_id(&mut self, id: i64) {
        let journal_id = self.active_journal.id.clone();
        let backup = if let Ok(db) = self.services.log_db.lock() {
            db.get_qso_by_id_scoped(id, &journal_id).ok().flatten()
        } else {
            None
        };
        let Some(backup_qso) = backup else {
            self.report_error(
                Msg::new(key::MSG_QSO_DELETE_ERROR_ID)
                    .arg("id", id)
                    .arg("err", "not found")
                    .text(self.gui.appearance.language),
            );
            return;
        };

        let result = {
            let db = self
                .services
                .log_db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            db.delete_qso_scoped(id, &journal_id)
        };
        match result {
            Ok(true) => {
                if self.log_view.undo_stack.len() >= 20 {
                    self.log_view.undo_stack.pop_back();
                }
                self.log_view
                    .undo_stack
                    .push_front(UndoAction::DeleteSingle {
                        journal_id,
                        qso: Box::new(backup_qso),
                    });
                self.log_view.redo_stack.clear();
                // Usunięte QSO nie może pozostać w zaznaczeniu (stabilne ID).
                self.log_view.selected_qso_ids.remove(&id);

                self.apply_removed_qsos(&[id]);
                self.gui.chrome.status_message = Some(
                    Msg::new(key::MSG_QSO_DELETED_ID)
                        .arg("id", id)
                        .text(self.gui.appearance.language),
                );
            }
            Ok(false) => {
                self.report_error(
                    Msg::new(key::MSG_QSO_DELETE_ERROR_ID)
                        .arg("id", id)
                        .arg("err", "not found")
                        .text(self.gui.appearance.language),
                );
            }
            Err(e) => {
                self.report_error(
                    Msg::new(key::MSG_QSO_DELETE_ERROR_ID)
                        .arg("id", id)
                        .arg("err", &e)
                        .text(self.gui.appearance.language),
                );
            }
        }
    }

    /// Cofa ostatnią operację mutującą (Undo — pojedyncze QSO lub partia) (DATA-004)
    pub fn perform_undo(&mut self) {
        if let Some(action) = self.log_view.undo_stack.pop_front() {
            match action {
                UndoAction::DeleteSingle { journal_id, qso } => {
                    let callsign = qso.callsign.clone();
                    let restored = *qso;
                    let result = {
                        let db = self
                            .services
                            .log_db
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        db.restore_qso_scoped(&journal_id, &restored)
                    };
                    match result {
                        Ok(id) => {
                            let mut redo_entry = restored;
                            redo_entry.id = Some(id);
                            self.log_view
                                .redo_stack
                                .push_front(UndoAction::DeleteSingle {
                                    journal_id,
                                    qso: Box::new(redo_entry),
                                });
                        }
                        Err(e) => {
                            self.report_error(
                                Msg::new(key::MSG_QSO_RESTORE_ERROR)
                                    .arg("err", e.to_string())
                                    .text(self.gui.appearance.language),
                            );
                            return;
                        }
                    }
                    self.rebuild_awards_full();
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::MSG_QSO_RESTORED_CALL)
                            .arg("call", &callsign)
                            .text(self.gui.appearance.language),
                    );
                }
                UndoAction::DeleteBatch { journal_id, qsos } => {
                    let count = qsos.len();
                    let result = {
                        let db = self
                            .services
                            .log_db
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        db.restore_multiple_qsos_scoped(&journal_id, &qsos)
                    };
                    match result {
                        Ok(restored_ids) => {
                            let mut redo_qsos = qsos;
                            for (q, id) in redo_qsos.iter_mut().zip(restored_ids) {
                                q.id = Some(id);
                            }
                            self.log_view
                                .redo_stack
                                .push_front(UndoAction::DeleteBatch {
                                    journal_id,
                                    qsos: redo_qsos,
                                });
                        }
                        Err(e) => {
                            self.report_error(
                                Msg::new(key::MSG_QSO_RESTORE_ERROR)
                                    .arg("err", e.to_string())
                                    .text(self.gui.appearance.language),
                            );
                            return;
                        }
                    }
                    self.rebuild_awards_full();
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::MSG_QSO_DELETED_MULTIPLE)
                            .arg("count", count)
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }

    /// Ponawia cofniętą operację (Redo — ponowne usunięcie) (DATA-004)
    pub fn perform_redo(&mut self) {
        if let Some(action) = self.log_view.redo_stack.pop_front() {
            match action {
                UndoAction::DeleteSingle { journal_id, qso } => {
                    let callsign = qso.callsign.clone();
                    let Some(id) = qso.id else {
                        self.report_error(
                            Msg::new(key::MSG_QSO_REDO_NO_ID)
                                .arg("callsign", &callsign)
                                .text(self.gui.appearance.language),
                        );
                        return;
                    };
                    let result = {
                        let db = self
                            .services
                            .log_db
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        db.delete_qso_scoped(id, &journal_id)
                    };
                    match result {
                        Ok(true) => {
                            self.log_view
                                .undo_stack
                                .push_front(UndoAction::DeleteSingle { journal_id, qso });
                        }
                        Ok(false) => {
                            self.report_error(
                                Msg::new(key::MSG_QSO_REDO_DELETE_ERROR)
                                    .arg("id", id)
                                    .arg("err", "not found in journal")
                                    .text(self.gui.appearance.language),
                            );
                            return;
                        }
                        Err(e) => {
                            self.report_error(
                                Msg::new(key::MSG_QSO_REDO_DELETE_ERROR)
                                    .arg("id", id)
                                    .arg("err", &e)
                                    .text(self.gui.appearance.language),
                            );
                            return;
                        }
                    }
                    self.rebuild_awards_full();
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::MSG_QSO_REDO_DELETED_CALL)
                            .arg("call", &callsign)
                            .text(self.gui.appearance.language),
                    );
                }
                UndoAction::DeleteBatch { journal_id, qsos } => {
                    let ids: Vec<i64> = qsos.iter().filter_map(|q| q.id).collect();
                    let count = ids.len();
                    let result = {
                        let db = self
                            .services
                            .log_db
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        db.delete_multiple_qsos_scoped(&ids, &journal_id)
                    };
                    match result {
                        Ok(_) => {
                            self.log_view
                                .undo_stack
                                .push_front(UndoAction::DeleteBatch { journal_id, qsos });
                        }
                        Err(e) => {
                            self.report_error(
                                Msg::new(key::MSG_QSO_REDO_DELETE_ERROR)
                                    .arg("id", ids.first().copied().unwrap_or(0))
                                    .arg("err", e.to_string())
                                    .text(self.gui.appearance.language),
                            );
                            return;
                        }
                    }
                    self.rebuild_awards_full();
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::MSG_QSO_DELETED_MULTIPLE)
                            .arg("count", count)
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }

    pub fn save_edited_qso(&mut self) {
        let mut warnings_toast: Option<String> = None;
        let mut stored: Option<QsoRecord> = None;
        if let Some(ref qso) = self.log_view.editing_qso {
            let Some(id) = qso.id else {
                return;
            };
            let warnings = qso.warnings();
            if !warnings.is_empty() {
                let warning_texts: Vec<String> = warnings
                    .iter()
                    .map(|w| w.msg().text(self.gui.appearance.language))
                    .collect();
                warnings_toast = Some(format!(
                    "{}: {}",
                    tr(key::LOG_WARNINGS_LABEL, self.gui.appearance.language),
                    warning_texts.join("; ")
                ));
            }
            // P-04: the ingestor does not reload the journal for awards; the single award
            // rebuild below runs on the in-memory view (or after a full reload when filtered).
            match self
                .services
                .ingestor
                .update_existing_scoped_deferred_awards(id, &self.active_journal.id, qso.clone())
            {
                Ok(Some(updated)) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::MSG_QSO_UPDATED_CALL)
                            .arg("call", &updated.callsign)
                            .text(self.gui.appearance.language),
                    );
                    stored = Some(updated);
                }
                Ok(None) => {
                    self.report_error(
                        Msg::new(key::MSG_QSO_UPDATE_ERROR_ID)
                            .arg("id", id)
                            .arg("err", "not found")
                            .text(self.gui.appearance.language),
                    );
                    return;
                }
                Err(crate::core::ingest::IngestError::Invalid(e)) => {
                    self.report_error(
                        Msg::new(key::MSG_QSO_CHANGES_NOT_SAVED)
                            .arg("reason", e.msg().text(self.gui.appearance.language))
                            .text(self.gui.appearance.language),
                    );
                    return;
                }
                Err(e) => {
                    self.report_error(
                        Msg::new(key::MSG_QSO_UPDATE_ERROR_ID)
                            .arg("id", id)
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                    return;
                }
            }
        }
        if let Some(msg) = warnings_toast {
            self.report_warning(msg);
        }
        self.log_view.editing_qso = None;
        // MED-08: `QsoLogged` dopiero po przebudowie dyplomów.
        let updated = stored.clone();
        match stored {
            Some(qso) if !self.log_view.buffer_is_filtered => {
                self.apply_stored_qso(&qso);
                let active_id = self.active_journal.id.clone();
                self.services
                    .awards_engine
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .rebuild_for_journal(&active_id, &self.log_view.recent_qsos);
                self.invalidate_cluster_badges();
            }
            _ => self.rebuild_awards_full(),
        }
        if let Some(qso) = updated {
            self.services.ingestor.publish_qso_updated(&qso);
        }
    }
}
