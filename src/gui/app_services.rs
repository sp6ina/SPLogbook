use super::SpLogApp;
use crate::core::i18n::{Msg, key, tr};
use std::sync::{Arc, Mutex};

impl SpLogApp {
    /// Zwraca istniejący klucz uwierzytelniający REST API lub generuje nowy (i zapisuje
    /// konfigurację), jeśli jeszcze nie istnieje. Klucz jest wymagany przez klientów
    /// w nagłówku `X-Api-Key`, aby zapobiec dostępowi z dowolnej strony/skryptu
    /// działającego lokalnie (serwer nasłuchuje na 127.0.0.1, ale CORS jest otwarty).
    pub fn ensure_rest_api_key(&mut self) -> String {
        self.config.normalize_rest_api_key();
        if self.config.rest_api_key.is_empty() {
            self.config.rest_api_key = crate::api::server::generate_api_key();
            self.save_station_config();
        }
        self.config.rest_api_key.clone()
    }

    /// Uruchamia wbudowany serwer REST API w osobnym zadaniu tokio, wykorzystując
    /// bieżący stan aplikacji (baza, znak wywoławczy, port, klucz API, spoty klastra,
    /// prefiksy DXCC, stan radia CAT i silnik dyplomowy).
    pub fn start_rest_api_server(&mut self) {
        let db = self.services.db.clone();
        let cs = self.config.station.callsign.clone();
        let port = self.runtime.rest_api_port;
        let key = self.ensure_rest_api_key();
        let spots_for_api = Arc::new(Mutex::new(self.cluster.spots.to_vec()));
        self.runtime.cluster_spots_api = Some(spots_for_api.clone());
        if let Ok(mut shared_rig) = self.cat.shared_state.write() {
            *shared_rig = self.cat.rig_state.clone();
        }
        let state = crate::api::server::ApiState::new(
            db,
            cs,
            spots_for_api,
            key,
            self.services.event_bus.clone(),
        )
        .with_station_context(
            self.services.prefix_matcher.clone(),
            self.cat.shared_state.clone(),
            self.services.awards_engine.clone(),
            self.runtime.api_reload_flag.clone(),
        )
        .with_shared_cat_runtime(self.runtime.cat_runtime_slot.clone())
        .with_ingestor(self.services.ingestor.clone());
        self.publish_cat_runtime();
        // Poprzedni serwer (jeśli działa) jest zatrzymywany i zwalnia port, zanim powstanie
        // nowy — ponowne włączenie API nie kończy się `AddrInUse` (H-03).
        let previous = self.runtime.rest_api_server.take();
        self.runtime
            .rest_api_bind_failed
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let bind_failed = self.runtime.rest_api_bind_failed.clone();
        let notices = self.runtime.notice_sender();
        self.runtime.rest_api_server = Some(
            crate::api::server::RestApiServerHandle::spawn_with_bind_callback(
                state,
                port,
                previous,
                move |err| {
                    bind_failed.store(true, std::sync::atomic::Ordering::SeqCst);
                    notices.send(
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::TOOLS_REST_API_BIND_FAILED)
                            .arg("port", port)
                            .arg("err", err),
                    );
                },
            ),
        );
    }

    /// Zatrzymuje serwer REST API i zwalnia jego port (wyłączenie API w menu, H-03).
    pub fn stop_rest_api_server(&mut self) {
        if let Some(server) = self.runtime.rest_api_server.take() {
            tokio::spawn(server.stop(std::time::Duration::from_secs(2)));
        }
    }

    /// Publikuje bieżący runtime CAT we wspólnym slocie REST API i proxy Hamlib (H-03).
    ///
    /// Czytelnicy slotu trzymają blokadę tylko na czas klonowania uchwytu, więc zapis
    /// zwykle udaje się od razu; w przeciwnym razie odbywa się w zadaniu tokio.
    pub fn publish_cat_runtime(&self) {
        let runtime = self.cat.runtime.clone();
        if let Ok(mut slot) = self.runtime.cat_runtime_slot.try_write() {
            *slot = runtime;
        } else {
            let slot = self.runtime.cat_runtime_slot.clone();
            tokio::spawn(async move {
                *slot.write().await = runtime;
            });
        }
    }

    pub fn connect_dx_cluster(&mut self) {
        self.disconnect_dx_cluster();

        if crate::cluster::telnet::is_dead_legacy_cluster_host(&self.config.cluster_host) {
            self.config.cluster_host = "dxcluster.pl".to_string();
            self.config.cluster_port = 8000;
        }

        let host = self.config.cluster_host.clone();
        let port = self.config.cluster_port;
        let call = if self.config.cluster_callsign.trim().is_empty() {
            self.config.station.callsign.clone()
        } else {
            self.config.cluster_callsign.trim().to_uppercase()
        };

        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let (cmd_tx, commands) = tokio::sync::mpsc::unbounded_channel();
        let (spot_tx, spots) = tokio::sync::mpsc::unbounded_channel();
        let backlog = std::sync::Arc::new(crate::cluster::telnet::ClusterBacklog::default());
        let link = crate::cluster::telnet::ClusterLink {
            events: crate::cluster::telnet::ClusterEvents::new(event_tx, backlog.clone()),
            commands,
            spots,
        };

        self.cluster.session.backlog = backlog;
        self.cluster.session.spot_tx = Some(spot_tx);
        self.cluster.event_rx = Some(event_rx);
        self.cluster.session.stop_tx = Some(stop_tx);
        self.cluster.cmd_tx = Some(cmd_tx);
        self.cluster.connecting = true;
        self.cluster.connected = false;
        self.cluster.status_text = Msg::new(key::CLUSTER_CONNECTING_TO)
            .arg("host", &host)
            .arg("port", port)
            .text(self.gui.appearance.language);

        tokio::spawn(async move {
            crate::cluster::telnet::DxClusterClient::run_with_events_and_commands(
                host, port, call, link, stop_rx,
            )
            .await;
        });
    }

    pub fn disconnect_dx_cluster(&mut self) {
        if let Some(stop_tx) = self.cluster.session.stop_tx.take() {
            let _ = stop_tx.send(true);
        }
        self.cluster.event_rx = None;
        self.cluster.cmd_tx = None;
        self.cluster.session.spot_tx = None;
        self.cluster.skimmer_control.disconnected();
        self.cluster.connected = false;
        self.cluster.connecting = false;
        self.cluster.status_text =
            tr(key::CLUSTER_DISCONNECTED, self.gui.appearance.language).to_string();
    }

    pub fn trigger_database_update(&mut self) {
        let lang = self.gui.appearance.language;
        let db_dir = self.database_dir();
        let tx = self.online.sync_log_tx.clone();
        let effects = self.online.sync_effect_tx.clone();
        let scp = self.services.scp_engine.clone();

        tokio::spawn(async move {
            let _ = std::fs::create_dir_all(&db_dir);
            let mut ok_parts = Vec::new();
            let mut err_parts = Vec::new();

            let scp_path = db_dir.join("MASTER.SCP");
            let scp_updated =
                match crate::cloud::updater::DatabaseUpdater::update_scp_file(&scp_path).await {
                    Ok(bytes) => {
                        ok_parts.push(format!("MASTER.SCP ({} KB)", bytes / 1024));
                        true
                    }
                    Err(e) => {
                        err_parts.push(format!("MASTER.SCP: {e}"));
                        false
                    }
                };

            let lotw_path = db_dir.join(crate::core::lotw_users::FILE_NAME);
            match crate::cloud::updater::DatabaseUpdater::update_lotw_users(&lotw_path).await {
                Ok(bytes) => {
                    ok_parts.push(format!("LoTW ({} KB)", bytes / 1024));
                    let _ =
                        effects.send(crate::gui::state::online_sync::SyncEffect::ReloadLotwUsers);
                }
                Err(e) => err_parts.push(format!("LoTW: {e}")),
            }

            let ag_path = db_dir.join(crate::core::eqsl_ag::FILE_NAME);
            match crate::cloud::updater::DatabaseUpdater::update_eqsl_ag(&ag_path).await {
                Ok(bytes) => {
                    ok_parts.push(format!("eQSL AG ({} KB)", bytes / 1024));
                    let _ = effects.send(crate::gui::state::online_sync::SyncEffect::ReloadEqslAg);
                }
                Err(e) => err_parts.push(format!("eQSL AG: {e}")),
            }

            // Przeładuj świeżo pobrany plik MASTER.SCP do pamięci silnika SCP
            if scp_updated
                && let Ok(file) = std::fs::File::open(&scp_path)
                && file.metadata().is_ok_and(|m| m.len() > 0)
            {
                let reader = std::io::BufReader::new(file);
                if let Ok(mut guard) = scp.lock() {
                    guard.load_from_reader(reader);
                }
            }

            if ok_parts.is_empty() {
                let prefix = tr(key::UPDATER_DB_UPDATE_FAILED, lang);
                let _ = tx.send((format!("{prefix}: {}", err_parts.join(" | ")), false));
            } else if err_parts.is_empty() {
                let prefix = tr(key::UPDATER_DB_UPDATE_SUCCESS, lang);
                let _ = tx.send((format!("{prefix}: {}", ok_parts.join(", ")), true));
                let _ = effects.send(crate::gui::state::online_sync::SyncEffect::RebuildLog);
            } else {
                let prefix = tr(key::UPDATER_DB_UPDATE_PARTIAL, lang);
                let text = crate::core::i18n::Msg::new(key::UPDATER_DB_UPDATE_PARTIAL_DETAIL)
                    .arg("prefix", prefix)
                    .arg("ok", ok_parts.join(", "))
                    .arg("err", err_parts.join("; "))
                    .text(lang);
                let _ = tx.send((text, true));
                let _ = effects.send(crate::gui::state::online_sync::SyncEffect::RebuildLog);
            }
        });

        let start_msg = tr(key::UPDATER_DOWNLOADING_DATABASES, lang).to_string();
        self.gui.chrome.status_message = Some(start_msg.clone());
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Info, start_msg);
    }

    /// Sprawdza najnowsze wydanie na GitHub w tle i zapisuje wynik do odbiornika.
    pub fn trigger_update_check(&mut self) {
        self.updates.update_check_status = Some(
            crate::core::i18n::tr(
                crate::core::i18n::key::UPDATE_CHECKING,
                self.gui.appearance.language,
            )
            .to_string(),
        );
        self.updates.update_available = None;
        let (tx, rx) = std::sync::mpsc::channel::<crate::cloud::updater::UpdateCheckOutcome>();
        self.updates.update_check_rx = Some(rx);
        tokio::spawn(async move {
            // H-01: równa wersja (`AlreadyUpToDate`) to „masz najnowszą wersję”, nie błąd.
            let outcome = crate::cloud::updater::UpdateCheckOutcome::from_release_result(
                crate::cloud::updater::latest_release().await,
                env!("CARGO_PKG_VERSION"),
            );
            let _ = tx.send(outcome);
        });
    }

    /// Pokazuje wynik ostatniej aktualizacji odczytany przy starcie (`D-08-MED-07`).
    ///
    /// Niepowodzenie otwiera okno aktualizacji: komunikat w rogu znika, a operator musi
    /// wiedzieć, która wersja działa i gdzie leży kopia plików.
    pub fn report_update_result(
        &mut self,
        result: &Result<
            Option<crate::cloud::updater::UpdateStartupOutcome>,
            crate::cloud::updater::UpdaterError,
        >,
        program_dir: &std::path::Path,
    ) {
        use crate::cloud::updater::{HelperResultCategory, InstallationType, ROLLBACK_DIR_NAME};
        let msg = match result {
            Ok(None) => return,
            Ok(Some(outcome)) if outcome.was_success => {
                let version = env!("CARGO_PKG_VERSION");
                return self.say(Msg::new(key::UPDATER_RESULT_SUCCESS).arg("version", version));
            }
            Ok(Some(outcome)) => {
                let detail = &outcome.sanitized_diagnostic_summary;
                log::error!("update {}: {detail}", outcome.attempt_id);
                // Kopię `.rollback` robi tylko aktualizacja plików w miejscu; instalator MSI albo
                // Inno Setup jej nie zostawia (`RD-4-LOW-03`).
                let backup = program_dir.join(ROLLBACK_DIR_NAME);
                let by_installer = [
                    InstallationType::WindowsMsi,
                    InstallationType::WindowsInnoSetup,
                ]
                .iter()
                .any(|kind| kind.as_str() == outcome.helper_engine);
                let text = match outcome.result_category {
                    HelperResultCategory::AbortedPreApply => key::UPDATER_RESULT_NOT_STARTED,
                    HelperResultCategory::FailedRollbackSucceeded => key::UPDATER_RESULT_RESTORED,
                    _ if by_installer || !backup.is_dir() => key::UPDATER_RESULT_REINSTALL,
                    _ => key::UPDATER_RESULT_MANUAL,
                };
                let text = Msg::new(text).arg("code", outcome.exit_code);
                text.arg("dir", backup.display().to_string())
            }
            Err(e) => Msg::new(key::UPDATER_RESULT_UNREADABLE).arg("err", e),
        };
        self.updates.update_install_status = Some(msg.text(self.gui.appearance.language));
        self.updates.show_update_window = true;
        self.fail(msg);
    }

    /// Pobiera i instaluje dostępną aktualizację w tle (self-replace + restart).
    pub fn trigger_update_install(&mut self) {
        // Drugie kliknięcie w trakcie instalacji niczego nie zaczyna (`D-08-MED-01`).
        if self.updates.is_installing() {
            return;
        }
        let Some(release) = self.updates.update_available.clone() else {
            return;
        };
        let verified_asset = release.verified_asset.clone();

        self.updates.update_install_status = Some(
            crate::core::i18n::Msg::new(crate::core::i18n::key::UPDATE_DOWNLOADING)
                .arg("version", &release.tag)
                .arg("file", verified_asset.filename())
                .arg(
                    "mb",
                    format!("{:.1}", verified_asset.declared_size() as f64 / 1_048_576.0),
                )
                .text(self.gui.appearance.language),
        );

        let (tx, rx) = std::sync::mpsc::channel::<crate::gui::state::UpdateInstallOutcome>();
        self.updates.update_install_rx = Some(rx);
        let lang = self.gui.appearance.language;
        tokio::spawn(async move {
            let result = crate::cloud::updater::install_update(&verified_asset).await;
            let _ = tx.send(update_install_outcome(result, lang));
        });
    }

    /// Uruchamia wątek odbiorczy JS8Call TCP API i podłącza kanały aktualizacji. Uchwyt
    /// wątku jest przechowywany, żeby zatrzymanie było deterministyczne (STAGE-V141 #6).
    pub fn start_js8call_listener(&mut self) {
        if self.digital.js8call_listener.is_some() {
            return;
        }
        let (state_tx, state_rx) =
            std::sync::mpsc::sync_channel(crate::digital::js8call::MAX_WAITING_STATES);
        let (qso_tx, qso_rx) =
            std::sync::mpsc::sync_channel(crate::digital::js8call::MAX_WAITING_QSOS);
        let client = crate::digital::js8call::Js8CallClient::new(
            self.digital.js8call_host.clone(),
            self.digital.js8call_port,
        )
        .with_link(self.new_js8_link());
        self.digital.js8call_listener = Some(client.start_managed_listener(state_tx, qso_tx));
        self.digital.js8call_state_rx = Some(state_rx);
        self.digital.js8call_qso_rx = Some(qso_rx);
        log::info!(
            "JS8Call listener started ({}:{})",
            self.digital.js8call_host,
            self.digital.js8call_port
        );
    }

    /// Zatrzymuje nasłuchiwanie JS8Call: sygnał zatrzymania i `join` wątku (ograniczone
    /// czasem połączenia 300 ms i odczytu 150 ms), potem czyści kanały odbiorcze.
    pub fn stop_js8call_listener(&mut self) {
        if let Some(mut listener) = self.digital.js8call_listener.take() {
            listener.stop();
        }
        // JS8Call nie wyśle tych QSO drugi raz.
        if let Some(waiting) = self.digital.js8call_qso_rx.take() {
            for logged in waiting.try_iter() {
                self.take_js8_qso(logged);
            }
        }
        self.digital.js8.disconnect();
        self.digital.js8call_state_rx = None;
        self.digital.js8call_state = crate::digital::js8call::Js8CallState::default();
        self.digital
            .tuning
            .forget(crate::gui::state::digital::JS8CALL_SOURCE);
        log::info!("JS8Call listener stopped");
    }
}

/// Komunikat i decyzja o zamknięciu aplikacji po instalacji aktualizacji (M-08).
pub(crate) fn update_install_outcome(
    result: Result<crate::cloud::updater::UpdateHandoff, crate::cloud::updater::UpdaterError>,
    lang: crate::core::i18n::Language,
) -> crate::gui::state::UpdateInstallOutcome {
    use crate::cloud::updater::UpdateHandoff;
    match result {
        Ok(UpdateHandoff::RestartAfterExit) => crate::gui::state::UpdateInstallOutcome {
            message: tr(key::UPDATER_DOWNLOADED_RESTART, lang).to_string(),
            close_application: true,
        },
        Ok(UpdateHandoff::InstallerStarted) => crate::gui::state::UpdateInstallOutcome {
            message: tr(key::UPDATER_INSTALLER_STARTED, lang).to_string(),
            close_application: true,
        },
        Err(e) => crate::gui::state::UpdateInstallOutcome {
            message: Msg::new(key::UPDATER_INSTALL_FAILED)
                .arg("err", &e)
                .text(lang),
            close_application: false,
        },
    }
}
