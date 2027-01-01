// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wykonawca wspólnej kolejki wysyłki (`v1.6.0` #4, `4B`).
//!
//! Każdy serwis ma własne zadanie, więc powolny TQSL nie zatrzymuje QRZ. Zadanie śpi, aż coś
//! będzie do wysłania ([`UploadHub::wake`] albo najbliższa próba z bazy), i nie zależy od
//! rysowania okna. Kolejność kroków jednej próby jest stała:
//!
//! 1. [`LogDatabase::take_upload_attempt`]: paczka zapisana jako „w locie”,
//! 2. jedno żądanie do serwisu,
//! 3. [`LogDatabase::finish_upload_attempt`]: wynik, znacznik przy QSO i kolejka razem.
//!
//! Zamknięcie programu nie czeka na sieć: przerwana próba ma po starcie wynik nieznany.

use crate::cloud::clublog::{Access, Budget, CLUBLOG_API_BATCH, ClubLogApi};
use crate::core::database::upload_checkpoint::CheckpointError;
use crate::core::database::upload_queue::{
    AttemptResult, QueueSummary, ServiceQueue, UploadAttempt,
};
use crate::core::database::{DbHandle, DeltaSink, LogDatabase, QsoChange, QsoDelta};
use crate::core::station::AppConfig;
use crate::core::upload_outcome::SendOutcome;
use crate::core::upload_plan::UploadTarget;
use std::collections::HashMap;
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// Najdłuższa drzemka zadania; budzik i tak przychodzi z [`UploadHub::wake`].
const LONGEST_SLEEP: Duration = Duration::from_secs(3600);
/// Przerwa po błędzie bazy (np. trwa podmiana pliku dziennika).
const DATABASE_PAUSE: Duration = Duration::from_secs(5);
/// Najczęstsze odświeżanie migawki w trakcie wysyłania: policzenie dużej kolejki kosztuje.
const REFRESH_EVERY: Duration = Duration::from_secs(1);
/// Po ilu nieudanych zapisach wyniku program mówi o tym operatorowi.
const SAVE_ATTEMPTS: usize = 5;

/// Dane logowania i ustawienia wysyłki. `Debug` ukrywa każdy sekret.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UploadCredentials {
    pub lotw_tqsl_path: String,
    pub lotw_station_location: String,
    pub eqsl_username: String,
    pub eqsl_password: String,
    pub clublog_callsign: String,
    pub clublog_email: String,
    pub clublog_password: String,
    pub clublog_api_key: String,
    pub clublog_token: String,
    pub clublog_account_callsign: String,
    pub qrz_api_key: String,
    pub hamqth_username: String,
    pub hamqth_password: String,
    pub cloudlog_url: String,
    pub cloudlog_api_key: String,
    pub cloudlog_station_id: String,
    /// Sprawdzone: to Wavelog, który przyjmuje paczki.
    pub cloudlog_is_wavelog: bool,
    pub hrdlog_username: String,
    pub hrdlog_upload_code: String,
}

impl std::fmt::Debug for UploadCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadCredentials")
            .field("lotw_tqsl_path", &self.lotw_tqsl_path)
            .field("lotw_station_location", &self.lotw_station_location)
            .field("eqsl_username", &self.eqsl_username)
            .field("eqsl_password", &"<redacted>")
            .field("clublog_callsign", &self.clublog_callsign)
            .field("clublog_email", &self.clublog_email)
            .field("clublog_password", &"<redacted>")
            .field("clublog_api_key", &"<redacted>")
            .field("clublog_token", &"<redacted>")
            .field("clublog_account_callsign", &self.clublog_account_callsign)
            .field("qrz_api_key", &"<redacted>")
            .field("hamqth_username", &self.hamqth_username)
            .field("hamqth_password", &"<redacted>")
            .field("cloudlog_url", &self.cloudlog_url)
            .field("cloudlog_api_key", &"<redacted>")
            .field("cloudlog_station_id", &self.cloudlog_station_id)
            .field("cloudlog_is_wavelog", &self.cloudlog_is_wavelog)
            .field("hrdlog_username", &self.hrdlog_username)
            .field("hrdlog_upload_code", &"<redacted>")
            .finish()
    }
}

/// Ile QSO naraz do Wavelog. Cloudlog dostaje po jednym, bo błąd w środku paczki przerywa ją, a
/// wcześniejsze QSO są już zapisane.
const WAVELOG_BATCH: usize = 50;

impl UploadCredentials {
    #[must_use]
    pub fn from_config(config: &AppConfig) -> Self {
        Self {
            lotw_tqsl_path: config.lotw_tqsl_path.clone(),
            lotw_station_location: config.lotw_station_name.clone(),
            eqsl_username: config.eqsl_username.clone(),
            eqsl_password: config.eqsl_password.clone(),
            clublog_callsign: config.clublog_callsign.clone(),
            clublog_email: config.clublog_email.clone(),
            clublog_password: config.clublog_password.clone(),
            clublog_api_key: config.clublog_api_key.clone(),
            clublog_token: config.clublog_token.clone(),
            clublog_account_callsign: config.clublog_account_callsign.clone(),
            qrz_api_key: config.qrz_api_key.clone(),
            hamqth_username: config.hamqth_username.clone(),
            hamqth_password: config.hamqth_password.clone(),
            cloudlog_url: config.cloudlog_url.clone(),
            cloudlog_api_key: config.cloudlog_api_key.clone(),
            cloudlog_station_id: config.cloudlog_station_id.clone(),
            cloudlog_is_wavelog: config.cloudlog_is_wavelog,
            hrdlog_username: config.hrdlog_username.clone(),
            hrdlog_upload_code: config.hrdlog_upload_code.clone(),
        }
    }

    /// Wartości, bez których serwis nie przyjmie niczego.
    fn of(&self, target: UploadTarget) -> Vec<&str> {
        match target {
            UploadTarget::Lotw => vec![&self.lotw_tqsl_path, &self.lotw_station_location],
            UploadTarget::Eqsl => vec![&self.eqsl_username, &self.eqsl_password],
            UploadTarget::ClubLog if self.uses_clublog_token() => vec![
                &self.clublog_callsign,
                &self.clublog_token,
                &self.clublog_account_callsign,
            ],
            UploadTarget::ClubLog => vec![
                &self.clublog_callsign,
                &self.clublog_email,
                &self.clublog_password,
                &self.clublog_api_key,
            ],
            UploadTarget::Qrz => vec![&self.qrz_api_key],
            UploadTarget::HamQth => vec![&self.hamqth_username, &self.hamqth_password],
            UploadTarget::Cloudlog => vec![&self.cloudlog_url, &self.cloudlog_api_key],
            UploadTarget::HrdLog => vec![&self.hrdlog_username, &self.hrdlog_upload_code],
        }
    }

    /// Podany token wybiera REST API; bez niego dane sprzed `v1.6.0` #4 działają jak dotąd.
    #[must_use]
    pub fn uses_clublog_token(&self) -> bool {
        !self.clublog_token.trim().is_empty()
    }

    /// Dostęp do REST API Club Log; `None`, gdy brakuje tokenu albo poprawnego znaku.
    #[must_use]
    pub fn clublog_access(&self) -> Option<Access> {
        Access::new(
            &self.clublog_token,
            &self.clublog_account_callsign,
            &self.clublog_callsign,
        )
    }

    /// Ile QSO idzie do serwisu naraz.
    #[must_use]
    pub fn batch_limit(&self, target: UploadTarget) -> usize {
        match target {
            UploadTarget::ClubLog if self.uses_clublog_token() => CLUBLOG_API_BATCH,
            UploadTarget::Cloudlog if self.cloudlog_is_wavelog => WAVELOG_BATCH,
            _ => target.batch_size(),
        }
    }

    /// Czy operator podał dane serwisu. Bez nich QSO czekają w kolejce.
    #[must_use]
    pub fn configured(&self, target: UploadTarget) -> bool {
        self.of(target).iter().all(|value| !value.trim().is_empty())
            && (target != UploadTarget::ClubLog
                || !self.uses_clublog_token()
                || self.clublog_access().is_some())
    }

    /// Serwisy, których dane różnią się od `other`: ich wstrzymanie przestaje obowiązywać.
    #[must_use]
    pub fn changed_from(&self, other: &Self) -> Vec<UploadTarget> {
        UploadTarget::ALL
            .into_iter()
            .filter(|target| {
                self.of(*target) != other.of(*target)
                    || (*target == UploadTarget::Cloudlog
                        && self.cloudlog_station_id != other.cloudlog_station_id)
            })
            .collect()
    }
}

/// Adresy serwisów. Poza testami istnieją tylko oficjalne.
#[derive(Clone, Debug)]
pub struct Endpoints {
    clublog: String,
    clublog_api: String,
    clublog_budget: Arc<Budget>,
    qrz: String,
    hamqth: String,
    hrdlog: String,
    #[cfg(test)]
    eqsl: String,
}

impl Endpoints {
    #[cfg(not(test))]
    fn official() -> Self {
        Self {
            clublog: crate::cloud::clublog::CLUBLOG_UPLOAD_URL.to_string(),
            clublog_api: crate::cloud::clublog::CLUBLOG_API_URL.to_string(),
            clublog_budget: Arc::default(),
            qrz: crate::cloud::qrz::QRZ_LOGBOOK_URL.to_string(),
            hamqth: crate::cloud::hamqth::HAMQTH_UPLOAD_URL.to_string(),
            hrdlog: crate::cloud::hrdlog::HRDLOG_UPLOAD_URL.to_string(),
        }
    }

    /// W testach domyślny adres to zamknięty port, więc żaden test nie dotrze do serwisu.
    #[cfg(test)]
    fn official() -> Self {
        Self::fake("http://127.0.0.1:1")
    }

    #[cfg(test)]
    pub(crate) fn fake(base: &str) -> Self {
        Self {
            clublog: format!("{base}/clublog"),
            clublog_api: format!("{base}/clublog"),
            clublog_budget: Arc::default(),
            qrz: format!("{base}/qrz"),
            hamqth: format!("{base}/hamqth"),
            hrdlog: format!("{base}/hrdlog"),
            eqsl: format!("{base}/eqsl"),
        }
    }
}

/// Odstęp między żądaniami do serwisu, żeby długa kolejka nie zasypała go pytaniami.
const fn spacing(target: UploadTarget) -> Duration {
    Duration::from_millis(match target {
        UploadTarget::ClubLog | UploadTarget::Eqsl | UploadTarget::Lotw => 5000,
        UploadTarget::Qrz | UploadTarget::HamQth | UploadTarget::HrdLog => 1000,
        UploadTarget::Cloudlog => 250,
    })
}

/// Treść do wysłania: powstaje z bieżącego stanu dziennika.
#[must_use]
pub fn payload(qsos: &[crate::core::qso::QsoRecord]) -> String {
    crate::core::adif::export_adif(qsos)
}

/// Wysyła jedną paczkę jednym żądaniem i klasyfikuje odpowiedź.
pub async fn send(
    attempt: &UploadAttempt,
    credentials: &UploadCredentials,
    endpoints: &Endpoints,
) -> Vec<(i64, SendOutcome)> {
    let adif = attempt.payload.as_str();
    let records = attempt.qsos.len();
    let c = credentials;
    let outcome = match attempt.target {
        UploadTarget::Lotw => {
            crate::cloud::lotw::send(
                &c.lotw_tqsl_path,
                &c.lotw_station_location,
                adif,
                attempt.other_call.as_ref(),
            )
            .await
        }
        UploadTarget::Eqsl => {
            let client = crate::cloud::eqsl::EqslClient::new(&c.eqsl_username, &c.eqsl_password);
            #[cfg(test)]
            let client = client.with_test_endpoint(&endpoints.eqsl);
            client.send(adif, records).await
        }
        UploadTarget::ClubLog if c.uses_clublog_token() => {
            let Some(access) = c.clublog_access() else {
                return attempt.all(&SendOutcome::Suspend("Club Log: token?".to_string()));
            };
            let api = ClubLogApi {
                base: &endpoints.clublog_api,
                budget: &endpoints.clublog_budget,
                access: &access,
            };
            return api.insert(&attempt.qsos).await;
        }
        UploadTarget::ClubLog => {
            crate::cloud::clublog::send_file(
                &endpoints.clublog,
                &c.clublog_callsign,
                &c.clublog_email,
                &c.clublog_password,
                &c.clublog_api_key,
                adif,
            )
            .await
        }
        UploadTarget::Qrz => {
            crate::cloud::qrz::insert(&endpoints.qrz, &c.qrz_api_key, adif, attempt.again).await
        }
        UploadTarget::HamQth => {
            crate::cloud::hamqth::send(
                &endpoints.hamqth,
                &c.hamqth_username,
                &c.hamqth_password,
                adif,
            )
            .await
        }
        UploadTarget::HrdLog => {
            crate::cloud::hrdlog::send(
                &endpoints.hrdlog,
                &c.hrdlog_username,
                &c.hrdlog_upload_code,
                adif,
            )
            .await
        }
        UploadTarget::Cloudlog => {
            crate::cloud::cloudlog::CloudlogClient::new(
                &c.cloudlog_url,
                c.cloudlog_api_key.clone(),
                c.cloudlog_station_id.clone(),
            )
            .send(adif, records)
            .await
        }
    };
    attempt.all(&outcome)
}

/// Wiadomość dla okna programu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadEvent {
    /// Te QSO dostały znacznik wysłania.
    Marked(Vec<i64>),
    /// Kolejka serwisu stanęła: nic więcej nie wyjdzie bez nowego QSO, czasu albo operatora.
    Settled {
        target: UploadTarget,
        sent: usize,
        rejected: usize,
        unknown: usize,
        reason: Option<String>,
    },
    /// Wynik wysyłki nadal nie jest zapisany; program próbuje dalej.
    NotSaved { target: UploadTarget },
    /// Serwis odmówił i jest wstrzymany.
    Suspended {
        target: UploadTarget,
        reason: String,
    },
}

/// Migawka kolejki z największą liczbą pozycji od ostatniego opróżnienia (pasek postępu).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueView {
    pub services: QueueSummary,
    pub peak: HashMap<&'static str, usize>,
    pub version: u64,
}

impl QueueView {
    #[must_use]
    pub fn of(&self, target: UploadTarget) -> crate::core::database::upload_queue::ServiceQueue {
        self.services
            .get(target.as_str())
            .cloned()
            .unwrap_or_default()
    }

    /// Zrobione i wszystkie pozycje trwającej wysyłki; `None`, gdy nic nie czeka na wysłanie.
    #[must_use]
    pub fn progress(&self, target: UploadTarget) -> Option<(usize, usize)> {
        let queue = self.services.get(target.as_str())?;
        let left = queue.waiting + queue.sending;
        let peak = self.peak.get(target.as_str()).copied().unwrap_or(left);
        (left > 0).then(|| (peak.saturating_sub(left), peak.max(left)))
    }

    /// Ile spraw we wszystkich serwisach czeka na decyzję operatora; pytanie o znak to jedna.
    #[must_use]
    pub fn decisions(&self) -> usize {
        let held = self.services.values().any(|queue| queue.held > 0);
        self.services
            .values()
            .map(ServiceQueue::decisions)
            .sum::<usize>()
            + usize::from(held)
    }

    fn next(&self, services: QueueSummary) -> Self {
        let mut peak = HashMap::new();
        for (service, queue) in &services {
            let left = queue.waiting + queue.sending;
            if left > 0 {
                let before = self.peak.get(service).copied().unwrap_or(0);
                peak.insert(*service, before.max(left));
            }
        }
        Self {
            services,
            peak,
            version: self.version + 1,
        }
    }
}

struct Shared {
    db: DbHandle,
    credentials: watch::Sender<UploadCredentials>,
    view: watch::Sender<QueueView>,
    wake: HashMap<UploadTarget, Notify>,
    events: mpsc::Sender<UploadEvent>,
    endpoints: Endpoints,
}

/// Uchwyt kolejki dla okna programu: budzi zadania i pokazuje ostatnią migawkę bez bazy.
#[derive(Clone)]
pub struct UploadHub(Arc<Shared>);

/// Budzik kolejki: po zatwierdzeniu każdej zmiany zapisanych QSO, skądkolwiek przyszła (okno,
/// tabela, cofnięcie, REST, LAN), zadania sprawdzają kolejkę. Poprawka przywraca do wysłania QSO
/// odrzucone przez serwis, a bez budzika czekałoby do [`LONGEST_SLEEP`].
struct Alarm(Weak<Shared>);

impl DeltaSink for Alarm {
    fn key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    fn deliver(&self, delta: &Arc<QsoDelta>) {
        let changed = matches!(**delta, QsoDelta::JournalReset { .. })
            || delta
                .changes()
                .iter()
                .any(|change| matches!(change, QsoChange::Updated { .. }));
        if let Some(shared) = self.0.upgrade().filter(|_| changed) {
            shared.wake.values().for_each(Notify::notify_one);
        }
    }
}

impl std::fmt::Debug for UploadHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadHub").finish_non_exhaustive()
    }
}

impl UploadHub {
    #[must_use]
    pub fn new(
        db: DbHandle,
        credentials: UploadCredentials,
    ) -> (Self, mpsc::Receiver<UploadEvent>) {
        Self::with_endpoints(db, credentials, Endpoints::official())
    }

    pub(crate) fn with_endpoints(
        db: DbHandle,
        credentials: UploadCredentials,
        endpoints: Endpoints,
    ) -> (Self, mpsc::Receiver<UploadEvent>) {
        let (events, received) = mpsc::channel();
        let shared = Shared {
            db,
            credentials: watch::Sender::new(credentials),
            view: watch::Sender::new(QueueView::default()),
            wake: UploadTarget::ALL
                .into_iter()
                .map(|target| (target, Notify::new()))
                .collect(),
            events,
            endpoints,
        };
        (Self(Arc::new(shared)), received)
    }

    /// Uruchamia po jednym zadaniu na serwis. Program robi to raz, po odzyskaniu kolejki.
    pub fn start(&self) {
        let alarm = Alarm(Arc::downgrade(&self.0));
        self.0.db.delta_hub().attach(Arc::new(alarm));
        for target in UploadTarget::ALL {
            let shared = Arc::clone(&self.0);
            tokio::spawn(async move { shared.serve(target).await });
        }
    }

    /// Ostatnia migawka kolejki; bez bazy i bez czekania.
    #[must_use]
    pub fn view(&self) -> QueueView {
        self.0.view.borrow().clone()
    }

    /// Ile spraw czeka na decyzję operatora; bez kopiowania migawki.
    #[must_use]
    pub fn decisions(&self) -> usize {
        self.0.view.borrow().decisions()
    }

    #[must_use]
    pub fn configured(&self, target: UploadTarget) -> bool {
        self.0.credentials.borrow().configured(target)
    }

    /// Licznik żądań do Club Log, wspólny dla kolejki i poborów.
    #[must_use]
    pub fn clublog_budget(&self) -> Arc<Budget> {
        Arc::clone(&self.0.endpoints.clublog_budget)
    }

    /// W kolejce serwisu coś się zmieniło: sprawdź ją teraz.
    pub fn wake(&self, target: UploadTarget) {
        if let Some(notify) = self.0.wake.get(&target) {
            notify.notify_one();
        }
    }

    pub fn wake_all(&self) {
        for target in UploadTarget::ALL {
            self.wake(target);
        }
    }

    /// Przyjmuje zapisane ustawienia. Zwraca serwisy, których dane się zmieniły: wstrzymane
    /// wracają do pracy.
    pub fn set_credentials(&self, credentials: UploadCredentials) -> Vec<UploadTarget> {
        let changed = credentials.changed_from(&self.0.credentials.borrow());
        self.0.credentials.send_replace(credentials);
        changed
    }

    /// Odświeża migawkę po zmianie zrobionej przez okno programu.
    pub fn publish(&self, services: QueueSummary) {
        self.0.publish(services);
    }
}

impl Shared {
    async fn serve(&self, target: UploadTarget) {
        let mut tally = AttemptResult::default();
        let mut shown = tokio::time::Instant::now();
        loop {
            let pause = match self.step(target, &mut tally).await {
                Ok(true) => {
                    if shown.elapsed() >= REFRESH_EVERY {
                        self.refresh().await;
                        shown = tokio::time::Instant::now();
                    }
                    // Test nie czeka na odstępy między żądaniami.
                    let pause = if cfg!(test) {
                        Duration::from_millis(1)
                    } else {
                        spacing(target)
                    };
                    tokio::time::sleep(pause).await;
                    continue;
                }
                Ok(false) => {
                    self.settle(target, &mut tally);
                    self.idle(target).await
                }
                Err(error) => {
                    log::warn!("Kolejka {}: {error}", target.as_str());
                    DATABASE_PAUSE
                }
            };
            if let Some(wake) = self.wake.get(&target) {
                let _ = tokio::time::timeout(pause, wake.notified()).await;
            }
        }
    }

    /// Jedna próba; `false`, gdy nie ma czego wysłać.
    async fn step(
        &self,
        target: UploadTarget,
        tally: &mut AttemptResult,
    ) -> Result<bool, CheckpointError> {
        let credentials = self.credentials.borrow().clone();
        if !credentials.configured(target) {
            return Ok(false);
        }
        let now = crate::cloud::scheduler::now_unix();
        let most = credentials.batch_limit(target);
        let attempt = self
            .write(move |db| db.take_upload_attempt(target, most, now, &payload))
            .await?;
        let Some(attempt) = attempt else {
            return Ok(false);
        };
        let outcomes = send(&attempt, &credentials, &self.endpoints).await;
        let result = self.save(target, &attempt.plan_id, outcomes).await?;
        if !result.sent.is_empty() {
            let _ = self.events.send(UploadEvent::Marked(result.sent.clone()));
        }
        if let Some(reason) = &result.suspended {
            log::warn!("Kolejka {}: wstrzymana: {reason}", target.as_str());
            let _ = self.events.send(UploadEvent::Suspended {
                target,
                reason: reason.clone(),
            });
        }
        tally.sent.extend(result.sent);
        tally.rejected += result.rejected;
        tally.unknown += result.unknown;
        tally.reason = result.reason.or_else(|| tally.reason.take());
        Ok(true)
    }

    /// Zapis wyniku, aż się uda: wynik jest tylko tutaj, a bez niego QSO wyszłoby drugi raz.
    /// Zamknięcie programu w tym czasie zostawia próbę „w locie”, po starcie z wynikiem
    /// nieznanym. Odmowa, której powtarzanie nie zmieni, kończy od razu.
    async fn save(
        &self,
        target: UploadTarget,
        plan_id: &str,
        outcomes: Vec<(i64, SendOutcome)>,
    ) -> Result<AttemptResult, CheckpointError> {
        // Test nie czeka sekundami.
        let pause = if cfg!(test) {
            Duration::from_millis(10)
        } else {
            DATABASE_PAUSE
        };
        let mut failed = 0;
        loop {
            let (plan_id, outcomes) = (plan_id.to_string(), outcomes.clone());
            let now = crate::cloud::scheduler::now_unix();
            let saved = self
                .write(move |db| db.finish_upload_attempt(&plan_id, &outcomes, now))
                .await;
            match saved {
                Err(CheckpointError::Database(error)) => {
                    failed += 1;
                    log::warn!("Kolejka {}: wynik niezapisany: {error}", target.as_str());
                }
                done => return done,
            }
            if failed == SAVE_ATTEMPTS {
                let _ = self.events.send(UploadEvent::NotSaved { target });
            }
            tokio::time::sleep(pause).await;
        }
    }

    fn settle(&self, target: UploadTarget, tally: &mut AttemptResult) {
        let done = std::mem::take(tally);
        if done.sent.is_empty() && done.rejected + done.unknown == 0 {
            return;
        }
        let _ = self.events.send(UploadEvent::Settled {
            target,
            sent: done.sent.len(),
            rejected: done.rejected,
            unknown: done.unknown,
            reason: done.reason,
        });
    }

    /// Ile spać do najbliższej próby.
    async fn idle(&self, target: UploadTarget) -> Duration {
        self.refresh().await;
        let queue = self.view.borrow().of(target);
        let ready = queue.suspended.is_none() && self.credentials.borrow().configured(target);
        match queue.next_at {
            Some(at) if ready => {
                let wait = at.saturating_sub(crate::cloud::scheduler::now_unix());
                Duration::from_secs(wait.max(1)).min(LONGEST_SLEEP)
            }
            _ => LONGEST_SLEEP,
        }
    }

    async fn refresh(&self) {
        match self.db.read(LogDatabase::upload_queue_summary).await {
            Ok(services) => self.publish(services),
            Err(error) => log::warn!("Kolejka: brak migawki: {error}"),
        }
    }

    fn publish(&self, services: QueueSummary) {
        self.view.send_if_modified(|view| {
            let changed = view.services != services;
            if changed {
                *view = view.next(services);
            }
            changed
        });
    }

    async fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&LogDatabase) -> Result<T, CheckpointError> + Send + 'static,
    ) -> Result<T, CheckpointError> {
        self.db
            .write(move |db| Ok(f(db)))
            .await
            .map_err(|error| CheckpointError::Database(error.to_string()))?
    }
}

#[cfg(test)]
#[path = "upload_worker_tests.rs"]
mod tests;
