// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Application runtime state and lifecycle policy.

use eframe::egui;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::cluster::telnet::DxSpot;

/// Policy controlling shutdown actions (such as automatic database backup on Drop).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShutdownPolicy {
    #[default]
    None,
    Backup,
}

/// Wynik zadania w tle (rotator, kopia zapasowa), który GUI pokazuje jako powiadomienie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundNotice {
    pub severity: crate::gui::state::ToastSeverity,
    pub msg: crate::core::i18n::Msg,
}

/// Uchwyt dla zadań w tle: wysyła powiadomienie i budzi pętlę GUI.
#[derive(Clone)]
pub struct NoticeSender {
    tx: std::sync::mpsc::Sender<BackgroundNotice>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl NoticeSender {
    /// Testy: nadawca bez kontekstu egui i odbiornik jego powiadomień.
    #[cfg(test)]
    pub(crate) fn for_tests() -> (Self, std::sync::mpsc::Receiver<BackgroundNotice>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            Self {
                tx,
                egui_ctx: Arc::new(Mutex::new(None)),
            },
            rx,
        )
    }

    pub fn send(&self, severity: crate::gui::state::ToastSeverity, msg: crate::core::i18n::Msg) {
        if self.tx.send(BackgroundNotice { severity, msg }).is_ok()
            && let Ok(guard) = self.egui_ctx.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.request_repaint();
        }
    }
}

/// Na czym pracuje dziennik (B-05).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LogStorage {
    /// Plik bazy dziennika.
    #[default]
    File,
    /// Ponowne otwarcie pliku zawiodło: modal blokuje pracę, a baza zastępcza w RAM
    /// odrzuca każdy zapis do czasu decyzji operatora.
    ReopenFailed { error: String },
    /// Operator jawnie wybrał pracę tylko w RAM: trwały baner, kopie na dysk wyłączone.
    MemoryOnly,
    /// Baza przywrócona do schematu poprzedniej wersji (D-10): ta wersja nie może jej już
    /// otworzyć bez ponownej migracji, więc modal pozwala wyłącznie zamknąć program, a baza
    /// zastępcza w RAM odrzuca każdy zapis.
    SchemaRolledBack { summary: String },
}

impl LogStorage {
    #[must_use]
    pub fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }
}

/// Stan kopii zapasowych w trakcie pracy programu.
pub struct BackupRuntime {
    /// Moment ostatniej próby kopii okresowej (start programu liczy się jak próba).
    pub last_periodic: std::time::Instant,
    /// Kopia okresowa w toku — kolejna nie startuje, dopóki ta się nie skończy.
    pub in_flight: Arc<AtomicBool>,
    /// Odcisk bazy z ostatniej udanej kopii okresowej.
    pub last_fingerprint: Option<crate::core::backup::DbFingerprint>,
    pub done_tx: std::sync::mpsc::Sender<crate::core::backup::DbFingerprint>,
    pub done_rx: std::sync::mpsc::Receiver<crate::core::backup::DbFingerprint>,
    /// Znacznik sesji (tylko w programie, nie w testach).
    pub session_marker: Option<crate::core::backup::SessionMarker>,
    /// Plik bazy, stan błędu po nieudanym ponownym otwarciu albo jawny tryb tylko-RAM.
    pub storage: LogStorage,
    /// Przywracanie kopii w tle.
    pub restore: Option<crate::gui::app::app_restore::RestoreTask>,
    pub temporary: crate::gui::app::app_restore::TemporaryLog,
    /// Przywrócony plik nie dał się otworzyć: jego kolejka wysyłki nie ma jeszcze oznaczenia.
    pub restored_queue: bool,
    /// QSO z programów cyfrowych, których nie przyjął podmieniony plik dziennika.
    pub refused: Vec<(crate::core::qso::QsoRecord, crate::core::ingest::QsoOrigin)>,
}

impl Default for BackupRuntime {
    fn default() -> Self {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        Self {
            last_periodic: std::time::Instant::now(),
            in_flight: Arc::new(AtomicBool::new(false)),
            last_fingerprint: None,
            done_tx,
            done_rx,
            session_marker: None,
            storage: LogStorage::File,
            restore: None,
            temporary: crate::gui::app::app_restore::TemporaryLog::default(),
            restored_queue: false,
            refused: Vec::new(),
        }
    }
}

/// Runtime flags, server handles, and polling timestamps.
pub struct AppRuntime {
    pub shutdown_policy: ShutdownPolicy,
    pub initial_cat_enabled: bool,
    pub rest_api_enabled: bool,
    pub rest_api_port: u16,
    pub api_reload_flag: Arc<AtomicBool>,
    pub cluster_spots_api: Option<Arc<Mutex<Vec<DxSpot>>>>,
    pub qrz_lookup_tx: std::sync::mpsc::Sender<crate::cloud::qrz::CallbookData>,
    pub qrz_lookup_rx: std::sync::mpsc::Receiver<crate::cloud::qrz::CallbookData>,
    pub egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    pub event_bus_rx: tokio::sync::broadcast::Receiver<crate::core::events::AppEvent>,
    notice_tx: std::sync::mpsc::Sender<BackgroundNotice>,
    pub notice_rx: std::sync::mpsc::Receiver<BackgroundNotice>,
    pub backup: BackupRuntime,
    pub adif_import: crate::gui::app::app_adif_import::AdifImportState,
    /// Trwa eksport dziennika do PDF albo GPX.
    pub log_export: Arc<AtomicBool>,
    /// Działający serwer REST API (H-03): zatrzymywany po wyłączeniu i przed restartem.
    pub rest_api_server: Option<crate::api::server::RestApiServerHandle>,
    /// Sygnał z wątku bindowania REST API, że port nie został zajęty.
    pub rest_api_bind_failed: Arc<AtomicBool>,
    /// Wspólny slot runtime CAT dla REST API i proxy Hamlib (H-03).
    pub cat_runtime_slot: crate::cat::runtime::SharedCatRuntime,
}

impl Default for AppRuntime {
    fn default() -> Self {
        let bus = crate::core::events::EventBus::default();
        Self::new(ShutdownPolicy::None, false, bus.subscribe())
    }
}

impl AppRuntime {
    pub fn new(
        shutdown_policy: ShutdownPolicy,
        initial_cat_enabled: bool,
        event_bus_rx: tokio::sync::broadcast::Receiver<crate::core::events::AppEvent>,
    ) -> Self {
        let (qrz_lookup_tx, qrz_lookup_rx) = std::sync::mpsc::channel();
        let (notice_tx, notice_rx) = std::sync::mpsc::channel();
        Self {
            shutdown_policy,
            initial_cat_enabled,
            rest_api_enabled: false,
            rest_api_port: 8080,
            api_reload_flag: Arc::new(AtomicBool::new(false)),
            cluster_spots_api: None,
            qrz_lookup_tx,
            qrz_lookup_rx,
            egui_ctx: Arc::new(Mutex::new(None)),
            event_bus_rx,
            notice_tx,
            notice_rx,
            backup: BackupRuntime::default(),
            adif_import: crate::gui::app::app_adif_import::AdifImportState::default(),
            log_export: Arc::new(AtomicBool::new(false)),
            rest_api_server: None,
            rest_api_bind_failed: Arc::new(AtomicBool::new(false)),
            cat_runtime_slot: crate::cat::runtime::shared_runtime(
                crate::cat::runtime::CatRuntime::new(),
            ),
        }
    }

    /// Nadawca powiadomień dla zadania uruchamianego w osobnym wątku lub na runtime tokio.
    pub fn notice_sender(&self) -> NoticeSender {
        NoticeSender {
            tx: self.notice_tx.clone(),
            egui_ctx: Arc::clone(&self.egui_ctx),
        }
    }

    /// Rejestruje kontekst egui do wybudzania pętli renderowania.
    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.egui_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    /// Budzik ekranu dla zadania w tle, które oddaje wynik własnym kanałem.
    pub fn repaint_waker(&self) -> impl Fn() + Send + Sync + 'static {
        let egui_ctx = Arc::clone(&self.egui_ctx);
        move || {
            if let Ok(guard) = egui_ctx.lock()
                && let Some(ctx) = guard.as_ref()
            {
                ctx.request_repaint();
            }
        }
    }

    /// Zgłasza żądanie odświeżenia ramki GUI (repaint) jeśli kontekst egui jest dostępny.
    pub fn request_repaint(&self) {
        self.repaint_waker()();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn default_matches_initial_values() {
        let rt = AppRuntime::default();
        assert_eq!(rt.shutdown_policy, ShutdownPolicy::None);
        assert!(!rt.initial_cat_enabled);
        assert!(!rt.rest_api_enabled);
        assert_eq!(rt.rest_api_port, 8080);
        assert!(!rt.api_reload_flag.load(Ordering::Relaxed));
        assert!(rt.cluster_spots_api.is_none());
        assert!(rt.qrz_lookup_rx.try_recv().is_err());
    }
}
