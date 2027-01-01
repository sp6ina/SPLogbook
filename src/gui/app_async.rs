// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cluster::telnet::ClusterEvent;
use crate::core::i18n::{Msg, key, tr};
use crate::digital::program_tuning::{FormState, Tuning};
use crate::gui::state::digital::JS8CALL_SOURCE;
use crate::gui::state::foreign_qso::QsoProgram;
use eframe::egui;

/// Najwięcej QSO z JS8Call zapisanych w jednej klatce; reszta czeka na następną.
const QSOS_PER_FRAME: usize = 8;

impl SpLogApp {
    /// Wczesna faza asynchroniczna: wtyczki, WSPR, synchronizacja API, upload scheduler, satelity i solar.
    pub fn poll_early_async_events(&mut self) {
        if let Some(e) = crate::media::audio_recorder::AudioRecorder::take_playback_error() {
            self.report_error(e.to_string());
        }
        // Plugin Rhai: odśwież migawkę stanu, wykonaj polecenia i odbierz wyniki zapytań
        if self.config.plugins_enabled && !self.is_restoring() {
            self.services
                .plugin_engine
                .set_language(self.gui.appearance.language.code());
            self.refresh_plugin_snapshot();
            self.process_plugin_commands();
            self.poll_plugin_lookup();
        }

        // Odbieranie wyników asynchronicznych operacji
        self.poll_wspr_results();
        self.sync_cluster_spots_api();
        self.poll_upload_events();
        self.refresh_satellite_tracking();
        self.poll_space_weather();
        self.poll_hearing();
        self.poll_psk_sending();
        self.poll_calendar();
        self.poll_background_notices();
        self.poll_adif_import();
        self.poll_backup_results();
        self.poll_cw_keyer();
        self.poll_stop_watch(std::time::Instant::now());
        self.run_backup_schedule(std::time::Instant::now());
    }

    /// Powiadomienia z zadań w tle (rotator, kopie zapasowe) trafiają do logu i na ekran.
    pub fn poll_background_notices(&mut self) {
        if self
            .runtime
            .rest_api_bind_failed
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            self.runtime.rest_api_enabled = false;
            self.runtime.rest_api_server = None;
        }
        while let Ok(notice) = self.runtime.notice_rx.try_recv() {
            let text = notice.msg.text(self.gui.appearance.language);
            match notice.severity {
                crate::gui::state::ToastSeverity::Error => log::error!("{text}"),
                crate::gui::state::ToastSeverity::Warning => log::warn!("{text}"),
                _ => log::info!("{text}"),
            }
            self.gui.chrome.push_status_toast(notice.severity, text);
        }
    }

    /// WSPR: sprawdź czy pobieranie zakończyło się
    pub fn poll_wspr_results(&mut self) {
        if self.wspr.loading
            && let Some(ref slot) = self.wspr.fetch_slot.clone()
            && let Ok(mut guard) = slot.try_lock()
            && let Some(result) = guard.take()
        {
            self.wspr.loading = false;
            self.wspr.fetch_slot = None;
            match result {
                Ok(spots) => {
                    self.wspr.spots = spots;
                    self.wspr.last_error = None;
                }
                Err(e) => {
                    self.wspr.last_error = Some(e.to_string());
                }
            }
        }
    }

    /// Synchronizuj cluster_spots z wątkiem REST API (gdy zmieni się rozmiar lub najnowszy spot)
    pub fn sync_cluster_spots_api(&mut self) {
        if let Some(ref api_slot) = self.runtime.cluster_spots_api.clone()
            && let Ok(mut guard) = api_slot.try_lock()
        {
            let changed = guard.len() != self.cluster.spots.len()
                || guard
                    .first()
                    .map(|s| (&s.dx_call, &s.time_utc, s.received_at))
                    != self
                        .cluster
                        .spots
                        .first()
                        .map(|s| (&s.dx_call, &s.time_utc, s.received_at));
            if changed {
                guard.clear();
                guard.extend_from_slice(&self.cluster.spots);
            }
        }
    }

    /// Główna faza asynchroniczna: zdarzenia EventBus, aktualizacje, CAT, REST API, proxy CAT, klaster, callbook, sync logi, WSJT-X, JS8Call, Multi-Op
    pub fn poll_main_async_events(&mut self, ctx: &egui::Context) {
        self.poll_journals();
        self.poll_log_check();
        self.poll_open_calls(ctx);
        self.poll_profile_switch(ctx);
        self.refresh_slot_status();
        self.poll_event_bus();
        self.poll_update_outcomes(ctx);
        self.poll_cat_outcomes();
        self.sync_cat_shared_state_and_api();
        self.poll_cat_proxy_commands();
        self.poll_cluster_events();
        self.poll_qrz_lookup();
        self.poll_online_sync_logs();
        // W trakcie przywracania kopii QSO czekają w kolejkach i trafią do nowej bazy.
        if !self.is_restoring() {
            self.poll_wsjtx();
            self.poll_js8call();
            self.poll_js8_window(std::time::Instant::now());
            self.poll_fldigi();
            self.poll_sync_events();
        }
        // Dopiero po odebraniu QSO: do tej chwili widać, że operator jeszcze pisze swój znak.
        self.poll_station();
        self.poll_call_history();
        self.poll_history();
        let now = jiff::Timestamp::now().as_second();
        let clock = self.feeds.clock.now().unix;
        let next = [
            self.remind_about_manual_time(clock),
            self.cluster.alerts.engine.next_event_in(now),
            self.next_reminder_in(now),
        ];
        if let Some(secs) = next.into_iter().flatten().min() {
            ctx.request_repaint_after(std::time::Duration::from_secs(secs));
        }
    }

    /// Odbiera i aplikuje asynchroniczne zdarzenia z centralnej magistrali EventBus
    pub fn poll_event_bus(&mut self) {
        loop {
            match self.runtime.event_bus_rx.try_recv() {
                Ok(event) => match event {
                    crate::core::events::AppEvent::Toast { level, message } => {
                        self.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::from_level(&level),
                            message,
                        );
                    }
                    crate::core::events::AppEvent::RigState {
                        frequency_hz,
                        mode,
                        connected: _,
                    } if frequency_hz > 0 => {
                        if let Some(band_def) =
                            crate::core::bandplan::get_band_by_freq(frequency_hz)
                        {
                            self.entry.follow_band(band_def.name);
                        }
                        // Ta sama reguła co przy odczycie wprost: radio nie zna nazwy `FT8`.
                        let same_digital = crate::core::entry_command::radio_keeps_digital_mode(
                            self.entry.live_mode(),
                            &self.cat.rig_state.mode,
                            &mode,
                        );
                        if crate::core::entry_command::follows_radio_mode(
                            &self.cat.rig_state.mode,
                            &mode,
                        ) && !same_digital
                        {
                            self.entry.follow_mode(&mode);
                        }
                    }
                    _ => {}
                },
                Err(
                    tokio::sync::broadcast::error::TryRecvError::Empty
                    | tokio::sync::broadcast::error::TryRecvError::Closed,
                ) => break,
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            }
        }
    }

    /// Wynik sprawdzania i instalowania aktualizacji
    pub fn poll_update_outcomes(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.updates.update_check_rx
            && let Ok(outcome) = rx.try_recv()
        {
            match outcome {
                crate::cloud::updater::UpdateCheckOutcome::UpToDate { local } => {
                    self.updates.update_check_status = Some(
                        Msg::new(key::UPDATER_LATEST_VERSION)
                            .arg("local", local)
                            .text(self.gui.appearance.language),
                    );
                }
                crate::cloud::updater::UpdateCheckOutcome::NewVersion(release) => {
                    self.updates.update_check_status = Some(
                        Msg::new(key::UPDATER_NEW_VERSION_AVAILABLE)
                            .arg("new", &release.tag)
                            .arg("local", env!("CARGO_PKG_VERSION"))
                            .text(self.gui.appearance.language),
                    );
                    self.updates.update_available = Some(*release);
                }
                crate::cloud::updater::UpdateCheckOutcome::UpdaterTooOld { needed } => {
                    self.updates.update_check_status = Some(
                        Msg::new(key::UPDATER_TOO_OLD)
                            .arg("needed", needed)
                            .text(self.gui.appearance.language),
                    );
                }
                crate::cloud::updater::UpdateCheckOutcome::Error(e) => {
                    self.updates.update_check_status = Some(
                        Msg::new(key::UPDATER_CHECK_ERROR)
                            .arg("err", e.clone())
                            .text(self.gui.appearance.language),
                    );
                }
            }
            self.updates.update_check_rx = None;
        }

        if let Some(rx) = &self.updates.update_install_rx
            && let Ok(outcome) = rx.try_recv()
        {
            // M-08: o zamknięciu decyduje jawne pole wyniku, nie treść komunikatu.
            self.updates.update_install_status = Some(outcome.message);
            self.updates.update_install_rx = None;
            if outcome.close_application {
                // Pomocnik lub instalator czeka na zakończenie tego procesu — zamknij aplikację.
                self.updates.pending_restart = true;
            }
        }

        if self.updates.pending_restart {
            self.updates.update_install_status = Some(
                tr(
                    key::UPDATER_INSTALLING_RESTART,
                    self.gui.appearance.language,
                )
                .to_string(),
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Odbiór asynchronicznego wyniku uruchomienia CatRuntime, testu probe oraz telemetrii
    pub fn poll_cat_outcomes(&mut self) {
        if let Some(ref rx) = self.cat.start_rx
            && let Ok(res) = rx.try_recv()
        {
            match res {
                Ok(rt) => {
                    if let Ok(guard) = self.runtime.egui_ctx.lock()
                        && let Some(ref ctx) = *guard
                    {
                        let ctx_clone = ctx.clone();
                        rt.set_wake_signal(move || {
                            ctx_clone.request_repaint();
                        });
                    }
                    self.cat.runtime = rt;
                    // REST API i proxy Hamlib korzystają odtąd z nowego runtime (H-03).
                    self.publish_cat_runtime();
                    self.cat.connected = true;
                    self.cat.test_result = Some(
                        tr(key::CAT_STARTED_SUCCESS, self.gui.appearance.language).to_string(),
                    );
                }
                Err(e) => {
                    // Nieudany start to CAT wyłączony, a nie oczekiwanie na połączenie.
                    self.cat.start_rx = None;
                    self.cat.connected = false;
                    self.cat.test_result = Some(
                        Msg::new(key::CAT_START_ERROR)
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
            self.report_cat_start_after_switch();
        }

        if let Some(ref rx) = self.cat.probe_rx
            && let Ok((probe_gen, res)) = rx.try_recv()
            && probe_gen == self.cat.probe_generation
        {
            self.cat.probe_running = false;
            match &res {
                Ok(r) => {
                    self.cat.probe_state = crate::cat::probe::ProbeState::Succeeded {
                        generation: probe_gen,
                        result: Box::new(r.clone()),
                    };
                }
                Err(e) => {
                    self.cat.probe_state = crate::cat::probe::ProbeState::Failed {
                        generation: probe_gen,
                        error: e.to_string(),
                    };
                }
            }
            self.cat.probe_result = Some(res);
            self.cat.probe_task = None;
        }

        let cat_snap = self.cat.runtime.snapshot();
        self.apply_active_rx_telemetry(&cat_snap);
        self.notice_tx_watchdog(&cat_snap);

        // Eliminacja niejawnego fallbacku na pierwsze radio z mapy (CAT-007 / R8 / HIL-COND-18).
        // Telemetria GUI odzwierciedla wyłącznie jawnie wybrany Active RX target.

        while let Ok(state) = self.cat.rotor_ack_rx.try_recv() {
            self.cat.rotor_state = state;
        }
    }

    /// Synchronizuj stan radia do współdzielonego stanu serwera proxy oraz REST API.
    ///
    /// STAGE-V141 #2 (P-11): kopia (z alokacją napisów) i blokada zapisu tylko wtedy, gdy stan
    /// się różni — w typowej klatce wystarcza porównanie pod blokadą odczytu. Wynik jest taki
    /// sam jak przy kopiowaniu w każdej klatce (także gdy ktoś inny zmienił stan współdzielony).
    pub fn sync_cat_shared_state_and_api(&mut self) {
        if self.config.cat_sharing_enabled || self.runtime.rest_api_enabled {
            let differs = self
                .cat
                .shared_state
                .read()
                .is_ok_and(|shared| *shared != self.cat.rig_state);
            if differs && let Ok(mut shared) = self.cat.shared_state.write() {
                shared.clone_from(&self.cat.rig_state);
            }
        }

        if self
            .runtime
            .api_reload_flag
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.rebuild_awards_full();
        }
    }

    /// Odbiór poleceń z serwera Hamlib proxy (wzorzec zbierz, potem zastosuj).
    ///
    /// Proxy wykonało już każde polecenie na radiu, a PTT przeszło przez `TxArbiter`.
    /// GUI wyłącznie odzwierciedla skutek w interfejsie i niczego nie wysyła drugi raz
    /// (B-07). Stan PTT pochodzi z telemetrii i stanu arbitra, nie z polecenia klienta.
    pub fn poll_cat_proxy_commands(&mut self) {
        use crate::cat::server::RigServerCommand;
        let mut proxy_cmds = Vec::new();
        let mut lagged = false;
        if let Some(ref mut rx) = self.cat.proxy_rx {
            loop {
                match rx.try_recv() {
                    Ok(cmd) => proxy_cmds.push(cmd),
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                        log::warn!(
                            "[CAT Proxy] Skipped {skipped} lagged proxy commands; refreshing full CAT snapshot"
                        );
                        lagged = true;
                    }
                    Err(
                        tokio::sync::broadcast::error::TryRecvError::Empty
                        | tokio::sync::broadcast::error::TryRecvError::Closed,
                    ) => break,
                }
            }
        }
        if lagged {
            let cat_snap = self.cat.runtime.snapshot();
            self.apply_active_rx_telemetry(&cat_snap);
        }
        for cmd in proxy_cmds {
            match cmd {
                RigServerCommand::SetFrequency(freq) => self.mirror_vfo_frequency(freq),
                RigServerCommand::SetSplitFrequency(freq) => {
                    self.cat.rig_state.tx_frequency_hz = Some(freq);
                }
                RigServerCommand::SetMode(mode) => self.mirror_vfo_mode(&mode),
                RigServerCommand::SetPtt(_) => {}
                RigServerCommand::SetVfo(vfo) => self.cat.rig_state.vfo = vfo,
                RigServerCommand::SetSplit { enabled, tx_vfo } => {
                    self.cat.set_known_split(enabled);
                    self.cat.rig_state.tx_vfo = tx_vfo;
                }
                RigServerCommand::SetRit(rit) => self.cat.rig_state.rit_hz = rit,
                RigServerCommand::SetXit(xit) => self.cat.rig_state.xit_hz = xit,
                RigServerCommand::SetPower(watts) => self.cat.rig_state.rf_power_watts = watts,
                RigServerCommand::SetPassband(pb) => self.cat.rig_state.passband_hz = pb,
            }
        }
    }

    /// Odbiór zdarzeń i spotów z klastra DX Telnet
    pub fn poll_cluster_events(&mut self) {
        let mut events: Vec<ClusterEvent> = self
            .cluster
            .event_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        self.cluster.session.backlog.received(events.len());
        events.extend(self.poll_award_spots());
        self.poll_spot_alerts(jiff::Timestamp::now().as_second());
        for evt in events {
            match evt {
                ClusterEvent::Connected { addr, login } => {
                    log::info!("DX cluster connected: {addr} (login: {login})");
                    let msg = Msg::new(key::CLUSTER_CONNECTED_TO)
                        .arg("addr", &addr)
                        .arg("login", &login)
                        .text(self.gui.appearance.language);
                    self.cluster.connected = true;
                    let now = jiff::Timestamp::now().as_second();
                    self.cluster.skimmer_control.connected(now);
                    self.cluster.alerts.connected_at = Some(now);
                    self.cluster.connecting = false;
                    self.cluster.status_text.clone_from(&msg);
                    self.gui
                        .chrome
                        .push_status_toast(crate::gui::state::ToastSeverity::Info, msg);
                    self.services
                        .event_bus
                        .publish(crate::core::events::AppEvent::ClusterStatus { connected: true });
                }
                ClusterEvent::Disconnected(reason) => {
                    log::warn!("DX cluster disconnected: {reason}");
                    self.cluster.skimmer_control.disconnected();
                    self.cluster.connected = false;
                    self.cluster.connecting = false;
                    self.cluster.status_text = Msg::new(key::CLUSTER_CONNECTION_LOST)
                        .arg("err", &reason)
                        .text(self.gui.appearance.language);
                    self.services
                        .event_bus
                        .publish(crate::core::events::AppEvent::ClusterStatus { connected: false });
                }
                ClusterEvent::Spot(spot) => self.accept_cluster_spot(spot),
                ClusterEvent::RawLine(line) => self.cluster.skimmer_control.line(&line),
                ClusterEvent::Wwv(report) => self.solar.set_wwv(report),
                ClusterEvent::OwnSpot { spot, sent } => self.note_own_spot(*spot, sent),
            }
        }

        let now_ts = jiff::Timestamp::now().as_second();
        self.sync_skimmer_spots(now_ts);
        self.prune_cluster_spots(now_ts);
    }

    /// Oddaje własny spot klientowi klastra. Bez połączenia nic nie czeka w kolejce, bo spot
    /// wysłany po kilku minutach byłby nieaktualny (`D-09-MED-05`).
    pub(crate) fn send_own_spot(&mut self, spot: crate::cluster::telnet::DxSpot) {
        let open = self.cluster.session.spot_tx.as_ref();
        let open = open.filter(|_| self.cluster.connected);
        let refused = match open {
            Some(tx) => tx.send(spot).err().map(|e| e.0),
            None => Some(spot),
        };
        if let Some(spot) = refused {
            self.note_own_spot(spot, false);
        }
    }

    fn note_own_spot(&mut self, spot: crate::cluster::telnet::DxSpot, sent: bool) {
        let lang = self.gui.appearance.language;
        let (severity, text) = if sent {
            let text = Msg::new(key::CLUSTER_SPOT_SENT)
                .arg("call", &spot.dx_call)
                .arg("freq", format!("{:.1}", spot.frequency_khz));
            let _ = self.ingest_spot(spot);
            (crate::gui::state::ToastSeverity::Success, text.text(lang))
        } else {
            (
                crate::gui::state::ToastSeverity::Error,
                tr(key::CLUSTER_SPOT_SEND_FAILED, lang).to_string(),
            )
        };
        self.gui.chrome.push_status_toast(severity, text);
    }

    /// Limity listy spotów z ustawień spotów.
    pub(crate) fn spot_limits(&self) -> crate::cluster::aggregator::SpotLimits {
        crate::cluster::aggregator::SpotLimits {
            max_spots: self.config.cluster_spots.max_count(),
            max_age_secs: self.config.cluster_spots.max_age_secs(),
        }
    }

    /// Przekazuje spot do agregatora spotów (źródło w `spot.origin.source`): współrzędne
    /// i odległość do skimmera z bazy prefiksów, walidacja, deduplikacja i limity listy.
    pub(crate) fn ingest_spot(
        &mut self,
        mut spot: crate::cluster::telnet::DxSpot,
    ) -> crate::cluster::aggregator::SpotIngest {
        crate::cluster::aggregator::sanitize_spot(&mut spot);
        self.locate_spot(&mut spot);
        self.locate_skimmer(&mut spot);
        self.note_reporter(&mut spot);
        let limits = self.spot_limits();
        let outcome = self.cluster.spots.ingest(spot, limits);
        if let crate::cluster::aggregator::SpotIngest::Rejected(reason) = outcome {
            log::debug!("Spot rejected: {reason:?}");
        }
        outcome
    }

    /// Spot z DX Clustera albo z API POTA/SOTA. Ponowne zgłoszenie tej samej stacji odświeża
    /// spot w agregatorze (wiek, komentarz, zgłaszający) bez utraty tagu POTA/SOTA (F-08);
    /// hooki pluginów działają tylko dla nowej stacji, a reguły alertów sprawdzają też kolejne
    /// zgłoszenia.
    fn accept_cluster_spot(&mut self, spot: crate::cluster::telnet::DxSpot) {
        use crate::cluster::aggregator::SpotIngest;
        self.note_skimmer_report(&spot);
        let report = self.spot_report(&spot);
        let now = jiff::Timestamp::now().as_second();
        let outcome = self.ingest_spot(spot);
        if outcome.is_accepted() {
            self.alert_on_report(report, now);
        }
        match outcome {
            SpotIngest::Rejected(_) => {}
            SpotIngest::Merged => {
                let spot = self.cluster.spots[0].clone();
                self.show_spot_on_sdr(&spot);
            }
            SpotIngest::New => {
                let spot = self.cluster.spots[0].clone();
                self.services
                    .event_bus
                    .publish(crate::core::events::AppEvent::DxSpot {
                        spotter: spot.spotter.clone(),
                        dx_call: spot.dx_call.clone(),
                        frequency_khz: spot.frequency_khz,
                        band: spot.band.clone(),
                        comment: spot.comment.clone(),
                        time_utc: spot.time_utc.clone(),
                        is_ft8: spot.is_ft8,
                        is_skimmer: spot.is_skimmer,
                    });
                self.show_spot_on_sdr(&spot);
                // Hook pluginów Rhai na nowy spot DX.
                self.services.plugin_engine.run_on_dx_spot(
                    &spot.spotter,
                    &spot.dx_call,
                    spot.frequency_khz,
                    &spot.band,
                    &spot.comment,
                    spot.is_ft8,
                );
                if self.services.plugin_engine.has_hook("on_spot_badge") {
                    let badge = self.cluster_spot_badge(&spot).id();
                    self.services.plugin_engine.run_on_spot_badge(
                        &spot.dx_call,
                        &spot.band,
                        spot.frequency_khz,
                        badge,
                    );
                }
            }
        }
    }

    /// F-08: uruchamia, zatrzymuje albo przestawia pobieranie spotów POTA i WWFF według ustawień
    /// i zwraca spoty zebrane od ostatniej klatki jako zdarzenia klastra. Sprawdzenie jest tanie
    /// (porównanie ustawień); sieć i odczyt plików obsługuje zadanie w tle.
    fn poll_award_spots(&mut self) -> Vec<ClusterEvent> {
        use crate::cluster::award_spots::{AwardSpotConfig, AwardSpotEvent, AwardSpotPoller};
        let wanted = self.config.cluster_spots.award_spot_config();
        let running = self
            .cluster
            .awards
            .poller
            .as_ref()
            .map(AwardSpotPoller::config);
        if running != Some(wanted).filter(AwardSpotConfig::is_enabled) {
            // Upuszczenie uchwytu zatrzymuje poprzednie zadanie.
            self.cluster.awards.poller = None;
            self.cluster.awards.errors.clear();
            if !wanted.wwff && !self.cluster.awards.agendas.is_empty() {
                self.cluster.awards.agendas = std::sync::Arc::default();
            }
            if wanted.is_enabled()
                && let Some(fetcher) = self.feeds.fetcher()
            {
                let wake = self.repaint_waker();
                self.cluster.awards.poller = Some(AwardSpotPoller::spawn(wanted, fetcher, wake));
            }
        }
        let Some(poller) = self.cluster.awards.poller.as_ref() else {
            return Vec::new();
        };
        let oldest = jiff::Timestamp::now().as_second() - self.spot_limits().max_age_secs;
        let errors = &mut self.cluster.awards.errors;
        let mut spots = Vec::new();
        for event in poller.drain() {
            match event {
                AwardSpotEvent::Spots {
                    program,
                    spots: new,
                } => {
                    errors.retain(|(failed, _)| *failed != program);
                    // WWFF trzyma spoty godzinami; za stare nie wchodzą na listę.
                    let fresh = new.into_iter().filter(|spot| spot.received_at >= oldest);
                    spots.extend(fresh.map(ClusterEvent::Spot));
                }
                AwardSpotEvent::Agendas(agendas) => {
                    self.cluster.awards.agendas = std::sync::Arc::new(agendas);
                }
                AwardSpotEvent::Unchanged(program) => {
                    errors.retain(|(failed, _)| *failed != program);
                }
                AwardSpotEvent::Failed { program, error } => {
                    log::warn!("{} spots not fetched: {error}", program.label());
                    errors.retain(|(failed, _)| *failed != program);
                    errors.push((program, error));
                }
            }
        }
        spots
    }

    /// Usuwa spoty starsze niż limit z ustawień i przycina listę do limitów agregatora.
    pub fn prune_cluster_spots(&mut self, now_ts: i64) {
        let limits = self.spot_limits();
        self.cluster.spots.prune(limits, now_ts);
    }

    /// Stosuje zmienione ustawienia spotów: po wyłączeniu dekodów CQ WSJT-X usuwa wpisy
    /// zgłoszone wyłącznie przez WSJT-X (scalone z innym źródłem zostają), uzgadnia z węzłem
    /// spoty skimmerów RBN, potem retencja i limity listy.
    pub fn apply_cluster_spot_settings(&mut self, now_ts: i64) {
        if !self.config.cluster_spots.wsjtx_cq_spots {
            self.cluster
                .spots
                .remove_source_only(crate::cluster::aggregator::SpotSource::Wsjtx);
        }
        if !self.config.js8.spots {
            self.cluster
                .spots
                .remove_source_only(crate::cluster::aggregator::SpotSource::Js8Call);
        }
        self.sync_skimmer_spots(now_ts);
        self.prune_cluster_spots(now_ts);
    }

    /// Uzgadnia opcję spotów skimmerów RBN z węzłem klastra: wysyła polecenie właściwe dla
    /// oprogramowania węzła albo prosi operatora o jego wybór, gdy nie udało się go rozpoznać.
    /// Wyłączenie opcji usuwa z listy wpisy zgłoszone wyłącznie przez skimmery.
    pub(crate) fn sync_skimmer_spots(&mut self, now_ts: i64) {
        use crate::cluster::skimmer_node::SkimmerAction;
        let enabled = self.config.cluster_spots.rbn_skimmer_spots;
        let style = self.config.cluster_spots.rbn_node_software;
        let lang = self.gui.appearance.language;
        if self.cluster.skimmer_control.switched_off(enabled) {
            self.cluster
                .spots
                .remove_source_only(crate::cluster::aggregator::SpotSource::Rbn);
        }
        match self.cluster.skimmer_control.poll(enabled, style, now_ts) {
            None => {}
            Some(SkimmerAction::Send(command)) => {
                let Some(cmd_tx) = &self.cluster.cmd_tx else {
                    return;
                };
                if cmd_tx.send(command.to_string()).is_ok() {
                    log::info!("DX cluster skimmer spots: sent {command}");
                    self.cluster.status_text = Msg::new(key::CLUSTER_RBN_COMMAND_SENT)
                        .arg("command", command)
                        .text(lang);
                }
            }
            Some(SkimmerAction::AskForStyle) => {
                log::warn!("DX cluster node software not recognised, no skimmer command sent");
                self.tell_about_skimmers(tr(key::CLUSTER_RBN_UNKNOWN_NODE, lang));
            }
            Some(SkimmerAction::AskForNodeFilter) => {
                log::info!("AR Cluster node: skimmer spots are left to the operator's filter");
                self.tell_about_skimmers(tr(key::CLUSTER_RBN_NODE_FILTER, lang));
            }
        }
    }

    /// Komunikat o spotach skimmerów, który wymaga działania operatora (status i toast).
    fn tell_about_skimmers(&mut self, message: &str) {
        self.cluster.status_text = message.to_string();
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Warning, message);
    }

    /// Odbiór asynchronicznych danych korespondenta z Callbook / HamQTH / Callook / QRZ
    pub fn poll_qrz_lookup(&mut self) {
        while let Ok(data) = self.runtime.qrz_lookup_rx.try_recv() {
            if data.callsign == self.entry.callsign.trim().to_uppercase() {
                let callsign = data.callsign.clone();
                if let Some(img) = &data.image_url {
                    self.gui
                        .dialogs
                        .photo_viewer_dialog
                        .remember_photo(&callsign, img);
                }
                if self.entry.autofill(
                    &callsign,
                    data.into(),
                    crate::gui::state::entry::Autofill::Refresh,
                ) {
                    self.recalculate_distance_from_grid();
                }
                self.gui.chrome.status_message = Some(
                    crate::core::i18n::Msg::new(crate::core::i18n::key::CALLBOOK_DATA_LOADED)
                        .arg("call", &callsign)
                        .arg("name", &self.entry.name)
                        .text(self.gui.appearance.language),
                );
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    crate::core::i18n::Msg::new(crate::core::i18n::key::CALLBOOK_STATION_LOADED)
                        .arg("call", &callsign)
                        .text(self.gui.appearance.language),
                );
            }
        }
    }

    /// Odbiór asynchronicznych komunikatów z synchronizacji online (LoTW, eQSL, Club Log, QRZ, Aktualizacje baz)
    /// Komunikaty i skutki zadań synchronizacji. `10B.1b` (`B-03`): komunikat sukcesu nie
    /// przebudowuje już dziennika — potwierdzenia QSL docierają deltami (`DeltaHub`), upload
    /// unieważnia tylko swoje wiersze w cache stron, a pełną przebudowę zleca wyłącznie
    /// [`crate::gui::state::online_sync::SyncEffect::RebuildLog`].
    pub fn poll_online_sync_logs(&mut self) {
        while let Ok((msg, success)) = self.online.sync_log_rx.try_recv() {
            self.online.online_sync_logs.push(msg.clone());
            if self.online.online_sync_logs.len() > 500 {
                let excess = self.online.online_sync_logs.len() - 500;
                self.online.online_sync_logs.drain(0..excess);
            }
            self.gui.chrome.status_message = Some(msg.clone());
            self.gui.chrome.push_status_toast(
                if success {
                    crate::gui::state::ToastSeverity::Success
                } else {
                    crate::gui::state::ToastSeverity::Info
                },
                msg,
            );
        }
        let mut rebuild = false;
        while let Ok(effect) = self.online.sync_effect_rx.try_recv() {
            match effect {
                crate::gui::state::online_sync::SyncEffect::RebuildLog => rebuild = true,
                crate::gui::state::online_sync::SyncEffect::ReloadLotwUsers => {
                    self.cluster.alerts.lotw.reload();
                }
                crate::gui::state::online_sync::SyncEffect::ReloadEqslAg => {
                    self.cluster.alerts.eqsl_ag.reload();
                }
                crate::gui::state::online_sync::SyncEffect::InvalidateRows(ids) => {
                    self.log.pages.invalidate(&ids);
                }
                crate::gui::state::online_sync::SyncEffect::AskFirstUpload(question) => {
                    self.online.first_upload = Some(question);
                }
                crate::gui::state::online_sync::SyncEffect::PlansListed(plans, say) => {
                    self.finish_interrupted_plans(plans, say);
                }
                crate::gui::state::online_sync::SyncEffect::QueueListed(list) => {
                    // Lista dziennika, który już nie jest aktywny, nie może nic pokazywać.
                    if list.journal == self.active_journal.id {
                        self.online.queue_list = list;
                    }
                }
                crate::gui::state::online_sync::SyncEffect::Fetched(service, result) => {
                    self.finish_confirm_fetch(service, *result);
                }
                crate::gui::state::online_sync::SyncEffect::Compared(journal, result) => {
                    self.finish_qrz_compare(journal, *result);
                }
                crate::gui::state::online_sync::SyncEffect::WavelogChecked(result) => {
                    self.finish_wavelog_check(*result);
                }
                crate::gui::state::online_sync::SyncEffect::WavelogNew(journal, result) => {
                    self.finish_wavelog_qsos(journal, *result);
                }
                crate::gui::state::online_sync::SyncEffect::CardRequests(journal, result) => {
                    self.finish_clublog_cards(journal, *result);
                }
                crate::gui::state::online_sync::SyncEffect::GapsFound(found) => {
                    self.finish_confirm_gaps(*found);
                }
                crate::gui::state::online_sync::SyncEffect::Rechecked(found) => {
                    self.finish_recheck(&found);
                }
            }
        }
        if rebuild {
            self.rebuild_awards_full();
        }
        self.poll_confirmations();
        self.poll_fetch_all();
    }

    /// Odbiór aktualizacji stanu i zalogowanych QSO z modułu JS8Call przez TCP API
    pub fn poll_js8call(&mut self) {
        let mut states = Vec::new();
        if let Some(ref rx) = self.digital.js8call_state_rx {
            states.extend(rx.try_iter());
        }
        for state in states {
            // Bez częstotliwości emisja trafia do formularza dopiero, gdy wiadomo, że JS8Call
            // jej nie poda.
            if state.connected && (state.dial_freq_hz > 0 || !state.asking) {
                self.digital.tuning.report(
                    JS8CALL_SOURCE,
                    &Tuning {
                        dial_hz: state.dial_freq_hz,
                        mode: "JS8".to_string(),
                    },
                );
            }
            self.digital.js8call_state = state;
        }
        self.apply_program_tuning();

        let logged: Vec<_> = (self.digital.js8call_qso_rx.as_ref())
            .map(|rx| rx.try_iter().take(QSOS_PER_FRAME).collect())
            .unwrap_or_default();
        if logged.len() == QSOS_PER_FRAME {
            self.runtime.request_repaint();
        }
        for qso in logged {
            match self.digital.js8call_state.remote {
                Some(address) => self.ask_about_qso(address, "JS8Call", QsoProgram::Js8Call, qso),
                None => self.handle_js8call_qso(qso),
            }
        }
    }

    /// Wpisuje do formularza strojenie, które zmienił program cyfrowy. Prawdziwy odczyt z radia
    /// ma pierwszeństwo: radio na innym paśmie znaczy, że program pracuje na innym radiu, a na
    /// tym samym paśmie program dodaje tylko emisję, której radio nie zna.
    pub(crate) fn apply_program_tuning(&mut self) {
        let Some(tuning) = self.digital.tuning.take(FormState {
            typing: self.entry.manual.is_none() && !self.entry.callsign.trim().is_empty(),
            band: self.entry.live_band(),
            mode: self.entry.live_mode(),
        }) else {
            return;
        };
        let band = crate::core::bandplan::get_band_by_freq(tuning.dial_hz).map(|band| band.name);
        let radio_hz = (self.cat.connected
            && self.cat.vfo.frequency_known
            && !self.cat.vfo.frequency_from_operator)
            .then_some(self.cat.rig_state.frequency_hz);
        if let Some(radio_hz) = radio_hz {
            let radio_band = crate::core::bandplan::get_band_by_freq(radio_hz).map(|b| b.name);
            if tuning.dial_hz > 0 && radio_band != band {
                return;
            }
        } else if tuning.dial_hz > 0 {
            self.cat.set_known_frequency(tuning.dial_hz);
            if let Some(band) = band {
                self.entry.follow_band(band);
            }
        }
        if !tuning.mode.is_empty() {
            self.entry.follow_mode(&tuning.mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::database::LogDatabase;
    use crate::core::prefix::PrefixMatcher;
    use crate::core::scp::ScpEngine;

    fn build_test_app() -> SpLogApp {
        let deps = AppDeps {
            log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
            prefix_matcher: Arc::new(PrefixMatcher::empty()),
            scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
        };
        let init = AppInit {
            config: AppConfig::default(),
            config_file_path: std::path::PathBuf::from("target/test_cfg.json"),
            active_db_path: std::path::PathBuf::from(":memory:"),
            shutdown_policy: ShutdownPolicy::None,
        };
        SpLogApp::for_tests(init, deps)
    }

    #[test]
    fn test_poll_early_async_events_without_network() {
        let mut app = build_test_app();
        app.poll_early_async_events();
        assert!(!app.wspr.loading);
    }

    #[test]
    fn test_poll_main_async_events_without_network() {
        let mut app = build_test_app();
        let ctx = egui::Context::default();
        app.poll_main_async_events(&ctx);
        assert_eq!(app.digital.wsjtx_packets_count, 0);
    }

    #[test]
    fn test_poll_online_sync_logs_receives_messages() {
        let mut app = build_test_app();
        let _ = app
            .online
            .sync_log_tx
            .send(("Synchronized 5 QSOs".to_string(), false));
        app.poll_online_sync_logs();
        assert_eq!(app.online.online_sync_logs.len(), 1);
        assert_eq!(app.online.online_sync_logs[0], "Synchronized 5 QSOs");
        assert_eq!(
            app.gui.chrome.status_message.as_deref(),
            Some("Synchronized 5 QSOs")
        );
    }

    #[test]
    fn test_poll_wsjtx_increments_packets() {
        let mut app = build_test_app();
        let _ = app
            .digital
            .wsjtx_tx
            .send(crate::digital::wsjtx::WsjtxMessage::Heartbeat {
                id: "WSJT-X".to_string(),
            });
        app.poll_wsjtx();
        assert_eq!(app.digital.wsjtx_packets_count, 1);
    }
}
