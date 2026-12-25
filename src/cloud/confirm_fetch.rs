// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobór potwierdzeń z LoTW, eQSL i QRZ (`v1.6.0` #4, `4B`): od kiedy pytać, dowód kompletności,
//! zapis do dziennika i dopiero na końcu nowy znacznik. Przerwanie w dowolnym miejscu zostawia
//! stary znacznik, więc następny pobór zaczyna od tego samego miejsca.

use crate::cloud::eqsl::EqslClient;
use crate::cloud::lotw::{self, LotwError};
use crate::cloud::qrz_logbook::{self, QrzError, QrzRecord, Which};
use crate::core::confirm_sync::{
    ConfirmService, ConfirmStore, EVERYTHING_SINCE, FetchState, FullReason, MarkerKey, Pending,
    RemoteConfirmation, Since, choose_since, merge_other_calls, merge_pending,
};
use crate::core::database::DbHandle;
use crate::core::database::confirm_match::{Applied, ConfirmScope, apply_confirmations};
use crate::core::i18n::{Msg, key};
use crate::core::log_compare::{Comparer, Comparison};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Jeden pobór. `Debug` nie pokazuje hasła.
#[derive(Clone)]
pub struct FetchJob {
    pub scope: ConfirmScope,
    /// Login; QRZ go nie potrzebuje i zostaje pusty.
    pub login: String,
    /// Hasło albo klucz API dziennika QRZ.
    pub password: String,
    /// Dane z kart drugiej stacji do uzupełnienia pustych pól (tylko LoTW).
    pub detail: bool,
    /// Polecenie „Pobierz wszystko od nowa”.
    pub everything: bool,
    pub stop: Arc<AtomicBool>,
}

impl std::fmt::Debug for FetchJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchJob")
            .field("scope", &self.scope)
            .field("login", &self.login)
            .field("password", &"<redacted>")
            .field("detail", &self.detail)
            .field("everything", &self.everything)
            .finish_non_exhaustive()
    }
}

impl FetchJob {
    /// Klucz znacznika: inny login, znak albo zapytanie to osobny znacznik.
    #[must_use]
    pub fn key(&self) -> MarkerKey {
        let detail = self.detail && self.scope.service == ConfirmService::Lotw;
        MarkerKey {
            service: self.scope.service,
            journal: self.scope.journal.clone(),
            login: self.login.trim().to_uppercase(),
            own_call: self.scope.journal_call.trim().to_uppercase(),
            query: if detail { "detail" } else { "" }.to_string(),
        }
    }
}

/// Adresy serwisów. Poza testami istnieją tylko oficjalne.
#[derive(Debug, Clone)]
pub struct FetchEndpoints {
    lotw: String,
    qrz: String,
    #[cfg(test)]
    eqsl: String,
}

impl FetchEndpoints {
    #[must_use]
    pub fn official() -> Self {
        // Test, który zapomni o atrapie, trafia w zamknięty port, a nie do serwisu.
        #[cfg(test)]
        return Self::fake("http://127.0.0.1:1");
        #[cfg(not(test))]
        Self {
            lotw: lotw::LOTW_REPORT_ENDPOINT.to_string(),
            qrz: crate::cloud::qrz::QRZ_LOGBOOK_URL.to_string(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fake(base: &str) -> Self {
        Self {
            lotw: format!("{base}/lotw"),
            qrz: format!("{base}/qrz"),
            eqsl: format!("{base}/eqsl"),
        }
    }
}

/// Dlaczego pobór się nie udał. Znacznik zostaje stary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Lotw(LotwError),
    Eqsl(String),
    Qrz(QrzError),
    Database(String),
    /// Potwierdzenia są w dzienniku, ale pliku ze znacznikiem nie dało się zapisać.
    Marker(String),
    Stopped,
}

impl FetchError {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Lotw(LotwError::AuthFailed) => Msg::new(key::CONFIRM_ERR_LOGIN),
            Self::Lotw(LotwError::Incomplete { declared, counted }) => {
                Msg::new(key::CONFIRM_ERR_INCOMPLETE)
                    .arg("declared", declared)
                    .arg("counted", counted)
            }
            Self::Lotw(error) => Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", error),
            Self::Eqsl(error) => Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", error),
            Self::Qrz(error) => error.msg(),
            Self::Database(error) => Msg::new(key::CONFIRM_ERR_DATABASE).arg("err", error),
            Self::Marker(error) => Msg::new(key::CONFIRM_ERR_MARKER).arg("err", error),
            Self::Stopped => Msg::new(key::CONFIRM_ERR_STOPPED),
        }
    }
}

/// Wynik poboru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchDone {
    pub scope: ConfirmScope,
    pub since: Since,
    /// Rekordy w raporcie.
    pub received: usize,
    /// Rekordy, których nie da się odczytać albo które nie są potwierdzeniem.
    pub refused: usize,
    pub applied: Applied,
    /// Lista bez pary się nie zmieściła i potrzebny jest pełny pobór.
    pub overflow: bool,
}

/// Raport serwisu po odczytaniu.
struct Report {
    items: Vec<RemoteConfirmation>,
    received: usize,
    /// Od kiedy pytać następnym razem; `None` zostawia poprzednią wartość.
    marker: Option<String>,
}

/// Pobiera, wpisuje do dziennika i zapisuje nowy znacznik — w tej kolejności.
pub async fn fetch(
    db: DbHandle,
    store: Arc<ConfirmStore>,
    job: FetchJob,
    endpoints: FetchEndpoints,
) -> Result<FetchDone, FetchError> {
    let key = job.key();
    let since = since_for(&db, &store, &job, &key).await?;
    let report = tokio::select! {
        report = download(&job, &since, &endpoints) => report?,
        () = stopped(&job.stop) => return Err(FetchError::Stopped),
    };
    if job.stop.load(Ordering::SeqCst) {
        return Err(FetchError::Stopped);
    }
    let now = crate::cloud::scheduler::now_unix();
    tokio::task::spawn_blocking(move || save(&db, &store, job, key, since, report, now))
        .await
        .map_err(|error| FetchError::Database(error.to_string()))?
}

/// Kończy się, gdy operator przerwie pobór; raport potrafi powstawać kilka minut.
async fn stopped(stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn since_for(
    db: &DbHandle,
    store: &ConfirmStore,
    job: &FetchJob,
    key: &MarkerKey,
) -> Result<Since, FetchError> {
    if !job.scope.service.is_incremental() {
        return Ok(Since::Everything(FullReason::Asked));
    }
    let states = store.of_journal(&job.scope.journal);
    let check = match states.iter().find(|state| state.key == *key) {
        Some(state) => {
            let (scope, witness) = (job.scope.clone(), state.witness);
            let other: Vec<String> = state.other_calls.keys().cloned().collect();
            let check = db
                .read(move |db| db.check_witness(&scope.journal, scope.service, &witness, &other))
                .await
                .map_err(|error| FetchError::Database(error.to_string()))?;
            Some(check)
        }
        None => None,
    };
    Ok(choose_since(&states, key, check, job.everything))
}

async fn download(
    job: &FetchJob,
    since: &Since,
    endpoints: &FetchEndpoints,
) -> Result<Report, FetchError> {
    match job.scope.service {
        ConfirmService::Lotw => {
            let from = match since {
                Since::Marker(marker) => marker.as_str(),
                Since::Everything(_) => EVERYTHING_SINCE,
            };
            let text = lotw::download_lotw_report_from(
                &endpoints.lotw,
                &job.login,
                &job.password,
                from,
                job.detail,
            )
            .await
            .map_err(FetchError::Lotw)?;
            let report = blocking(move || lotw::read_lotw_report(&text)).await?;
            let report = report.map_err(FetchError::Lotw)?;
            Ok(Report {
                received: report.records,
                items: report.confirmations,
                marker: report.last_qsl,
            })
        }
        ConfirmService::Eqsl => {
            let from = match since {
                Since::Marker(marker) => Some(marker.as_str()),
                Since::Everything(_) => None,
            };
            let client = EqslClient::new(&job.login, &job.password);
            #[cfg(test)]
            let client = client.with_test_inbox_endpoint(&endpoints.eqsl);
            let text = client
                .download_inbox_adif(from)
                .await
                .map_err(|error| FetchError::Eqsl(error.to_string()))?;
            let today = jiff::tz::Offset::UTC
                .to_datetime(jiff::Timestamp::now())
                .date();
            let (items, received) = blocking(move || crate::cloud::eqsl::read_inbox(&text)).await?;
            Ok(Report {
                marker: crate::cloud::eqsl::next_since(&items, today),
                items,
                received,
            })
        }
        ConfirmService::Qrz => {
            let mut items = Vec::new();
            let take = |page: Vec<QrzRecord>| {
                items.extend(page.iter().filter_map(QrzRecord::confirmation));
            };
            let (url, key) = (&endpoints.qrz, &job.password);
            let received = qrz_logbook::fetch_all(url, key, Which::Confirmed, &job.stop, take)
                .await
                .map_err(qrz_error)?;
            Ok(Report {
                items,
                received,
                marker: None,
            })
        }
    }
}

fn qrz_error(error: QrzError) -> FetchError {
    match error {
        QrzError::Stopped => FetchError::Stopped,
        error => FetchError::Qrz(error),
    }
}

/// Porównuje dziennik z całym dziennikiem w QRZ. Niczego nie zapisuje.
pub async fn compare_with_qrz(
    db: DbHandle,
    job: FetchJob,
    endpoints: FetchEndpoints,
) -> Result<Comparison, FetchError> {
    let journal = job.scope.journal.clone();
    let (rows, mut own_calls) = db
        .read(move |db| db.compare_rows(&journal))
        .await
        .map_err(|error| FetchError::Database(error.to_string()))?;
    own_calls.insert(job.scope.journal_call.trim().to_uppercase());
    let mut comparer = Comparer::new(rows, own_calls);
    let take = |page: Vec<QrzRecord>| {
        for record in page {
            comparer.push(record.into_qso());
        }
    };
    let (url, key) = (&endpoints.qrz, &job.password);
    tokio::select! {
        done = qrz_logbook::fetch_all(url, key, Which::Everything, &job.stop, take) => {
            done.map_err(qrz_error)?;
        }
        () = stopped(&job.stop) => return Err(FetchError::Stopped),
    }
    blocking(move || comparer.finish()).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, FetchError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| FetchError::Database(error.to_string()))
}

/// Zapis raportu. Czekające z poprzednich poborów są dopasowywane razem z nowymi.
fn save(
    db: &DbHandle,
    store: &ConfirmStore,
    job: FetchJob,
    key: MarkerKey,
    since: Since,
    report: Report,
    now: u64,
) -> Result<FetchDone, FetchError> {
    let old = match since {
        Since::Marker(_) => store.get(&key),
        Since::Everything(_) => None,
    };
    let (mut waiting, mut other_calls, old_marker) = old.map_or_else(Default::default, |old| {
        (old.pending, old.other_calls, old.marker)
    });
    let refused = report.received.saturating_sub(report.items.len());
    let rechecked = waiting.iter().map(|item| item.confirmation.clone());
    let items: Vec<RemoteConfirmation> = rechecked.chain(report.items).collect();
    let stop = || job.stop.load(Ordering::SeqCst);
    let applied = apply_confirmations(db, &job.scope, items, &stop)
        .map_err(|error| FetchError::Database(error.to_string()))?
        .ok_or(FetchError::Stopped)?;
    waiting.clear();
    let overflow = merge_pending(&mut waiting, applied.pending.clone());
    merge_other_calls(&mut other_calls, applied.other_calls.clone());
    let scope = job.scope.clone();
    let witness = db
        .read_blocking(move |db| db.confirm_witness(&scope.journal, scope.service))
        .map_err(|error| FetchError::Database(error.to_string()))?;
    store
        .put(FetchState {
            key,
            marker: report.marker.or(old_marker),
            witness,
            fetched_at: now,
            last_new: applied.new.len(),
            pending: waiting,
            overflow,
            other_calls,
        })
        .map_err(|error| FetchError::Marker(error.to_string()))?;
    Ok(FetchDone {
        scope: job.scope,
        since,
        received: report.received,
        refused,
        applied,
        overflow,
    })
}

/// Próbuje dopasować czekające potwierdzenia po imporcie ADIF albo poprawce QSO. `calls`
/// zawęża pracę do zmienionych stacji; `None` sprawdza wszystkie. Bez sieci.
pub(crate) fn recheck_pending(
    db: &DbHandle,
    store: &ConfirmStore,
    journal: &str,
    journal_call: &str,
    calls: Option<&HashSet<String>>,
) -> Result<Vec<(ConfirmService, Applied)>, FetchError> {
    let touched = |item: &Pending| {
        calls.is_none_or(|calls| calls.contains(&item.confirmation.callsign.trim().to_uppercase()))
    };
    let mut results = Vec::new();
    for state in store.of_journal(journal) {
        let (check, mut rest): (Vec<_>, Vec<_>) = state.pending.into_iter().partition(touched);
        if check.is_empty() {
            continue;
        }
        let scope = ConfirmScope {
            service: state.key.service,
            journal: journal.to_string(),
            journal_call: journal_call.to_string(),
        };
        let items = check.into_iter().map(|item| item.confirmation).collect();
        let applied = apply_confirmations(db, &scope, items, &|| false)
            .map_err(|error| FetchError::Database(error.to_string()))?
            .unwrap_or_default();
        rest.extend(applied.pending.iter().cloned());
        store
            .update_pending(&state.key, state.fetched_at, rest)
            .map_err(|error| FetchError::Marker(error.to_string()))?;
        if !applied.new.is_empty() {
            results.push((scope.service, applied));
        }
    }
    Ok(results)
}

#[cfg(test)]
#[path = "confirm_fetch_tests.rs"]
mod tests;
