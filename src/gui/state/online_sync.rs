// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Online synchronization UI state (LoTW, eQSL, Club Log, etc.).

use crate::cloud::confirm_fetch::NewQsosMark;
use crate::cloud::confirm_fetch::{CardRequests, FetchDone, FetchError};
use crate::cloud::upload_plan::UploadTarget;
use crate::cloud::upload_worker::UploadEvent;
use crate::cloud::wavelog::{ServerInfo, WavelogError};
use crate::core::confirm_sync::ConfirmService;
use crate::core::database::confirm_match::Applied;
use crate::core::database::upload_checkpoint::InterruptedUploadPlan;
use crate::core::database::upload_queue::{ChangedQso, QueueItem};
use crate::core::log_compare::Comparison;
use crate::gui::clublog_view::ClubLogUi;
use crate::gui::confirm_fetch_view::ConfirmUi;
use crate::gui::online_sync_upload::FirstUpload;
use crate::gui::services_view::{GapsFound, ServicesUi};
use crate::gui::wavelog_view::WavelogUi;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, atomic::Ordering};

/// Strażnik znacznika „operacja w toku”: zwalnia flagę przy dowolnym zakończeniu zadania
/// (sukces, błąd lub anulowanie), więc przycisk w UI nie zostaje zablokowany na stałe.
#[derive(Debug)]
pub struct BusyGuard(Arc<AtomicBool>);

impl BusyGuard {
    /// Zapala znacznik do zwolnienia strażnika.
    #[must_use]
    pub fn take(flag: &Arc<AtomicBool>) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(Arc::clone(flag))
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Zakładka okna synchronizacji online.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncTab {
    #[default]
    Services,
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
#[derive(Debug, Clone, PartialEq)]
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
    /// Pierwsza wysyłka dziennika do serwisu wymaga decyzji operatora.
    AskFirstUpload(FirstUpload),
    /// Przerwane plany po pracy w tle i zdanie o jej wyniku.
    PlansListed(Vec<InterruptedUploadPlan>, Option<String>),
    /// Lista pozycji kolejki do okna.
    QueueListed(QueueList),
    /// Wynik poboru potwierdzeń.
    Fetched(ConfirmService, Box<Result<FetchDone, FetchError>>),
    /// Wynik porównania dziennika z QRZ.
    Compared(String, Box<Result<Comparison, FetchError>>),
    WavelogChecked(Box<Result<ServerInfo, WavelogError>>),
    /// QSO dopisane w Wavelog, porównane z dziennikiem.
    WavelogNew(String, Box<Result<(Comparison, NewQsosMark), FetchError>>),
    /// Prośby o kartę z Club Log dla dziennika.
    CardRequests(String, Box<Result<CardRequests, FetchError>>),
    /// QSO, które dałyby nowy kraj albo pasmo w DXCC.
    GapsFound(Box<GapsFound>),
    /// Czekające potwierdzenia, które znalazły swoje QSO.
    Rechecked(Vec<(ConfirmService, Applied)>),
}

/// Pozycje jednego serwisu i liczby QSO zmienionych po wysłaniu, wczytane w tle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueList {
    /// Dziennik, którego dotyczą zmienione QSO.
    pub journal: String,
    pub target: Option<UploadTarget>,
    pub items: Vec<QueueItem>,
    pub changed: BTreeMap<&'static str, usize>,
    /// Zmienione QSO, które w QRZ zastępuje się pojedynczo.
    pub overwrite: Vec<ChangedQso>,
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
    /// Wyniki wykonawcy kolejki wysyłki.
    pub upload_events: Option<mpsc::Receiver<UploadEvent>>,
    /// Pytanie przed pierwszą wysyłką do serwisu, które czeka na odpowiedź.
    pub first_upload: Option<FirstUpload>,
    /// Serwis rozwinięty w oknie kolejki i jego pozycje.
    pub queue_open: Option<UploadTarget>,
    pub queue_list: QueueList,
    /// Dla jakiego serwisu i wersji migawki lista została zamówiona.
    pub queue_listed: Option<(Option<UploadTarget>, u64, String)>,
    /// Trwa pobieranie potwierdzeń z LoTW (wyłącznie informacja zwrotna w UI).
    pub lotw_download_busy: Arc<AtomicBool>,
    /// Trwa pobieranie skrzynki odbiorczej eQSL (wyłącznie informacja zwrotna w UI).
    pub eqsl_download_busy: Arc<AtomicBool>,
    /// Trwa odczyt dziennika QRZ: potwierdzenia albo porównanie.
    pub qrz_download_busy: Arc<AtomicBool>,
    /// Trwa odczyt trafień z Club Log.
    pub clublog_download_busy: Arc<AtomicBool>,
    /// Pobieranie potwierdzeń: znaczniki, wynik i czekające.
    pub confirm: ConfirmUi,
    /// Zakładka „Potwierdzenia i serwisy”.
    pub services: ServicesUi,
    /// Zakładka Club Log: praca w tle i prośby o kartę.
    pub clublog: ClubLogUi,
    /// Trwa odczyt potwierdzeń z Wavelog.
    pub wavelog_download_busy: Arc<AtomicBool>,
    pub wavelog: WavelogUi,
    /// Przerwane plany wysyłki z trwałych checkpointów (F-07). Odświeżane po starcie, po
    /// przejściu na zakładkę kolejki, przyciskiem i po każdej akcji — nigdy przy rysowaniu.
    pub interrupted_plans: Vec<InterruptedUploadPlan>,
    /// Plan, którego odrzucenie czeka na potwierdzenie operatora.
    pub pending_discard: Option<String>,
    /// Trwa praca na przerwanych planach; ich przyciski czekają.
    pub plans_busy: bool,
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
            upload_events: None,
            first_upload: None,
            queue_open: None,
            queue_list: QueueList::default(),
            queue_listed: None,
            lotw_download_busy: Arc::new(AtomicBool::new(false)),
            eqsl_download_busy: Arc::new(AtomicBool::new(false)),
            qrz_download_busy: Arc::default(),
            clublog_download_busy: Arc::default(),
            confirm: ConfirmUi::default(),
            services: ServicesUi::default(),
            clublog: ClubLogUi::default(),
            wavelog_download_busy: Arc::default(),
            wavelog: WavelogUi::default(),
            interrupted_plans: Vec::new(),
            pending_discard: None,
            plans_busy: false,
        }
    }

    /// Oznacza pobieranie LoTW jako „w toku”; flaga wraca do `false` po zwolnieniu strażnika.
    #[must_use]
    pub fn begin_lotw_download(&self) -> BusyGuard {
        BusyGuard::take(&self.lotw_download_busy)
    }

    /// Oznacza pobieranie eQSL jako „w toku”; flaga wraca do `false` po zwolnieniu strażnika.
    #[must_use]
    pub fn begin_eqsl_download(&self) -> BusyGuard {
        BusyGuard::take(&self.eqsl_download_busy)
    }

    /// Znacznik trwającego poboru serwisu.
    #[must_use]
    pub const fn fetch_busy(&self, service: ConfirmService) -> &Arc<AtomicBool> {
        match service {
            ConfirmService::Lotw => &self.lotw_download_busy,
            ConfirmService::Eqsl => &self.eqsl_download_busy,
            ConfirmService::Qrz => &self.qrz_download_busy,
            ConfirmService::ClubLog => &self.clublog_download_busy,
            ConfirmService::Wavelog => &self.wavelog_download_busy,
        }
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
        assert_eq!(state.active_tab, SyncTab::Services);
        assert_eq!(state.online_sync_logs.len(), 0);
        assert!(state.sync_log_rx.try_recv().is_err());
        assert!(!state.lotw_download_busy.load(Ordering::SeqCst));
        assert!(!state.eqsl_download_busy.load(Ordering::SeqCst));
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
