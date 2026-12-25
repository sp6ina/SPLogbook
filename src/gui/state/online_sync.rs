// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Online synchronization UI state (LoTW, eQSL, Club Log, etc.).

use crate::cloud::upload_plan::UploadTarget;
use crate::core::database::upload_checkpoint::InterruptedUploadPlan;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::Ordering};

/// Strażnik znacznika „operacja w toku”: zwalnia flagę przy dowolnym zakończeniu zadania
/// (sukces, błąd lub anulowanie), więc przycisk w UI nie zostaje zablokowany na stałe.
#[derive(Debug)]
pub struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Postęp wysyłki jednej usługi (F-04).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadProgress {
    pub done_batches: usize,
    pub total_batches: usize,
    pub cancel_requested: bool,
}

#[derive(Debug)]
struct ActiveUpload {
    done_batches: usize,
    total_batches: usize,
    /// Flaga anulowania tej wysyłki: zatrzymuje kolejne paczki, ale nigdy nie zamienia braku
    /// dowodu akceptacji w sukces.
    upload_cancel: Arc<AtomicBool>,
}

/// Wysyłki w toku — najwyżej jedna na usługę, każda z własną flagą anulowania (F-04).
///
/// Wcześniej była jedna wspólna flaga, którą każdy start wysyłki zerował, więc nowa wysyłka
/// innej usługi mogła odwołać anulowanie trwającej.
#[derive(Debug, Clone, Default)]
pub struct UploadActivity(Arc<Mutex<HashMap<UploadTarget, ActiveUpload>>>);

impl UploadActivity {
    fn runs(&self) -> MutexGuard<'_, HashMap<UploadTarget, ActiveUpload>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Rejestruje wysyłkę usługi; `None`, gdy ta usługa już wysyła.
    #[must_use]
    pub fn begin(&self, target: UploadTarget, total_batches: usize) -> Option<UploadRun> {
        let mut runs = self.runs();
        if runs.contains_key(&target) {
            return None;
        }
        let upload_cancel = Arc::new(AtomicBool::new(false));
        runs.insert(
            target,
            ActiveUpload {
                done_batches: 0,
                total_batches,
                upload_cancel: Arc::clone(&upload_cancel),
            },
        );
        Some(UploadRun {
            tracker: UploadTracker {
                activity: self.clone(),
                target,
            },
            upload_cancel,
        })
    }

    /// Postęp wysyłki usługi, `None`, gdy nic nie wysyła.
    #[must_use]
    pub fn progress(&self, target: UploadTarget) -> Option<UploadProgress> {
        self.runs().get(&target).map(|run| UploadProgress {
            done_batches: run.done_batches,
            total_batches: run.total_batches,
            cancel_requested: run.upload_cancel.load(Ordering::SeqCst),
        })
    }

    /// Żąda anulowania wysyłki usługi; `false`, gdy ta usługa nic nie wysyła.
    pub fn cancel(&self, target: UploadTarget) -> bool {
        self.runs()
            .get(&target)
            .map(|run| run.upload_cancel.store(true, Ordering::SeqCst))
            .is_some()
    }

    /// Żąda anulowania wszystkich trwających wysyłek.
    pub fn cancel_all(&self) {
        for run in self.runs().values() {
            run.upload_cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Czy któraś trwająca wysyłka ma zlecone anulowanie.
    #[must_use]
    pub fn any_cancel_requested(&self) -> bool {
        self.runs()
            .values()
            .any(|run| run.upload_cancel.load(Ordering::SeqCst))
    }
}

/// Licznik postępu wysyłki przekazywany do zadania, które wysyła paczki (F-04).
#[derive(Debug, Clone)]
pub struct UploadTracker {
    activity: UploadActivity,
    target: UploadTarget,
}

impl UploadTracker {
    /// Zalicza jedną paczkę (wysłaną, pominiętą albo z wynikiem z checkpointu).
    pub fn batch_finished(&self) {
        if let Some(run) = self.activity.runs().get_mut(&self.target) {
            run.done_batches = (run.done_batches + 1).min(run.total_batches);
        }
    }
}

/// Strażnik wysyłki w toku: przy dowolnym końcu zadania (sukces, błąd, anulowanie) zwalnia
/// usługę, więc jej przycisk wysyłki nie zostaje zablokowany na stałe (F-04).
#[derive(Debug)]
pub struct UploadRun {
    tracker: UploadTracker,
    upload_cancel: Arc<AtomicBool>,
}

impl UploadRun {
    /// Flaga anulowania tej wysyłki (sprawdzana przed każdą paczką).
    #[must_use]
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.upload_cancel)
    }

    #[must_use]
    pub fn tracker(&self) -> UploadTracker {
        self.tracker.clone()
    }
}

impl Drop for UploadRun {
    fn drop(&mut self) {
        self.tracker.activity.runs().remove(&self.tracker.target);
    }
}

/// Zakładka okna synchronizacji online.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncTab {
    #[default]
    Lotw,
    Eqsl,
    Clublog,
    QrzHamqth,
    CloudlogHrdlog,
    Fldigi,
    Js8Call,
    PskReporter,
    N1mm,
    Databases,
    Queue,
    Logs,
}

/// Skutek zadania synchronizacji dla stanu dziennika, osobno od komunikatu w logu
/// (`10B.1b`, `B-03`): komunikat „sukces” nie wymusza już pełnej przebudowy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEffect {
    /// Zmienione dane referencyjne (aktualizacja baz): przebudowa indeksu, SCP i dyplomów.
    RebuildLog,
    /// Pobrano nową listę użytkowników LoTW.
    ReloadLotwUsers,
    /// Pobrano nową listę eQSL AG.
    ReloadEqslAg,
    /// Zmienione kolumny spoza `LogIndex` i dyplomów (`*_qsl_sent` po uploadzie, bez delty):
    /// wyłącznie unieważnienie tych wierszy w cache stron.
    InvalidateRows(Vec<i64>),
}

/// State for the online synchronization window and log channel.
#[derive(Debug)]
pub struct OnlineSyncUiState {
    pub show_online_sync_window: bool,
    /// Aktywna zakładka okna (polecenia mogą otworzyć okno na wskazanej zakładce, H-09).
    pub active_tab: SyncTab,
    pub online_sync_logs: Vec<String>,
    /// Komunikat logu i jego ważność (`true` = sukces); bez skutków dla dziennika.
    pub sync_log_tx: mpsc::Sender<(String, bool)>,
    pub sync_log_rx: mpsc::Receiver<(String, bool)>,
    /// Skutki zadań synchronizacji dla dziennika ([`SyncEffect`], `B-03`).
    pub sync_effect_tx: mpsc::Sender<SyncEffect>,
    pub sync_effect_rx: mpsc::Receiver<SyncEffect>,
    /// Wysyłki w toku z postępem i flagą anulowania każdej usługi (F-04).
    ///
    /// Anulowanie zatrzymuje kolejne paczki, ale nigdy nie zamienia braku
    /// dowodu akceptacji w sukces.
    pub uploads: UploadActivity,
    /// Trwa pobieranie potwierdzeń z LoTW (wyłącznie informacja zwrotna w UI).
    pub lotw_download_busy: Arc<AtomicBool>,
    /// Trwa pobieranie skrzynki odbiorczej eQSL (wyłącznie informacja zwrotna w UI).
    pub eqsl_download_busy: Arc<AtomicBool>,
    /// Przerwane plany wysyłki z trwałych checkpointów (F-07). Odświeżane po starcie, po
    /// przejściu na zakładkę kolejki, przyciskiem i po każdej akcji — nigdy przy rysowaniu.
    pub interrupted_plans: Vec<InterruptedUploadPlan>,
    /// Plan, którego odrzucenie czeka na potwierdzenie operatora.
    pub pending_discard: Option<String>,
}

impl OnlineSyncUiState {
    pub fn new() -> Self {
        let (sync_log_tx, sync_log_rx) = mpsc::channel();
        let (sync_effect_tx, sync_effect_rx) = mpsc::channel();
        Self {
            show_online_sync_window: false,
            active_tab: SyncTab::default(),
            online_sync_logs: Vec::new(),
            sync_log_tx,
            sync_log_rx,
            sync_effect_tx,
            sync_effect_rx,
            uploads: UploadActivity::default(),
            lotw_download_busy: Arc::new(AtomicBool::new(false)),
            eqsl_download_busy: Arc::new(AtomicBool::new(false)),
            interrupted_plans: Vec::new(),
            pending_discard: None,
        }
    }

    /// Oznacza pobieranie LoTW jako „w toku”; flaga wraca do `false` po zwolnieniu strażnika.
    #[must_use]
    pub fn begin_lotw_download(&self) -> BusyGuard {
        self.lotw_download_busy.store(true, Ordering::SeqCst);
        BusyGuard(Arc::clone(&self.lotw_download_busy))
    }

    /// Oznacza pobieranie eQSL jako „w toku”; flaga wraca do `false` po zwolnieniu strażnika.
    #[must_use]
    pub fn begin_eqsl_download(&self) -> BusyGuard {
        self.eqsl_download_busy.store(true, Ordering::SeqCst);
        BusyGuard(Arc::clone(&self.eqsl_download_busy))
    }

    /// Żąda anulowania wszystkich trwających wysyłek.
    pub fn request_upload_cancel(&self) {
        self.uploads.cancel_all();
    }

    /// Czy któraś trwająca wysyłka ma zlecone anulowanie.
    pub fn upload_cancel_requested(&self) -> bool {
        self.uploads.any_cancel_requested()
    }
}

impl Default for OnlineSyncUiState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = OnlineSyncUiState::default();
        assert!(!state.show_online_sync_window);
        assert_eq!(state.active_tab, SyncTab::Lotw);
        assert_eq!(state.online_sync_logs.len(), 0);
        assert!(state.sync_log_rx.try_recv().is_err());
        assert!(!state.lotw_download_busy.load(Ordering::SeqCst));
        assert!(!state.eqsl_download_busy.load(Ordering::SeqCst));
    }

    /// F-04: jedna wysyłka na usługę, własne anulowanie, postęp i zwolnienie przy końcu.
    #[test]
    fn upload_activity_allows_one_run_per_service() {
        let state = OnlineSyncUiState::default();
        let lotw = state
            .uploads
            .begin(UploadTarget::Lotw, 3)
            .expect("first LoTW run");
        assert!(
            state.uploads.begin(UploadTarget::Lotw, 1).is_none(),
            "a second LoTW upload is refused"
        );
        let eqsl = state
            .uploads
            .begin(UploadTarget::Eqsl, 2)
            .expect("eQSL runs in parallel");

        lotw.tracker().batch_finished();
        assert_eq!(
            state.uploads.progress(UploadTarget::Lotw),
            Some(UploadProgress {
                done_batches: 1,
                total_batches: 3,
                cancel_requested: false
            })
        );

        assert!(state.uploads.cancel(UploadTarget::Lotw));
        assert!(lotw.cancel_flag().load(Ordering::SeqCst));
        assert!(
            !eqsl.cancel_flag().load(Ordering::SeqCst),
            "cancelling LoTW leaves eQSL alone"
        );
        assert!(state.upload_cancel_requested());

        drop(lotw);
        assert_eq!(state.uploads.progress(UploadTarget::Lotw), None);
        assert!(!state.uploads.cancel(UploadTarget::Lotw));
        assert!(
            state.uploads.begin(UploadTarget::Lotw, 1).is_some(),
            "the service is free again"
        );

        state.request_upload_cancel();
        assert!(eqsl.cancel_flag().load(Ordering::SeqCst), "cancel all");
    }

    #[test]
    fn busy_guard_releases_flag_on_drop() {
        let state = OnlineSyncUiState::default();
        let guard = state.begin_lotw_download();
        assert!(state.lotw_download_busy.load(Ordering::SeqCst));
        assert!(!state.eqsl_download_busy.load(Ordering::SeqCst));
        drop(guard);
        assert!(!state.lotw_download_busy.load(Ordering::SeqCst));

        let guard = state.begin_eqsl_download();
        assert!(state.eqsl_download_busy.load(Ordering::SeqCst));
        drop(guard);
        assert!(!state.eqsl_download_busy.load(Ordering::SeqCst));
    }
}
