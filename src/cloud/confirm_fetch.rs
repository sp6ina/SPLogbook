// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobór potwierdzeń z LoTW, eQSL, QRZ i Wavelog oraz trafień z Club Log (`v1.6.0` #4, `4B`):
//! od kiedy pytać, dowód kompletności, zapis do dziennika i dopiero na końcu nowy znacznik.
//! Przerwanie w dowolnym miejscu zostawia stary znacznik, więc następny pobór zaczyna od tego
//! samego miejsca.

use crate::cloud::clublog::{Access, Budget, ClubLogApi, ClubLogError, List};
use crate::cloud::eqsl::EqslClient;
use crate::cloud::lotw::{self, LotwError};
use crate::cloud::qrz_logbook::{self, QrzError, QrzRecord, Which};
use crate::cloud::wavelog::{Page, Server, WavelogError, WavelogRecord};
use crate::core::confirm_sync::{
    ConfirmService, ConfirmStore, EVERYTHING_SINCE, FetchState, FullReason, MarkerKey, NEW_QSOS,
    Pending, RemoteConfirmation, Since, Witness, choose_since, merge_other_calls, merge_pending,
};
use crate::core::database::DbHandle;
use crate::core::database::confirm_match::{
    Applied, CardRequest, ConfirmScope, apply_confirmations, apply_secondhand,
};
use crate::core::i18n::{Msg, key};
use crate::core::log_compare::{Comparer, Comparison};
use std::collections::{BTreeMap, HashSet};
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
    /// Token i znaki Club Log; tylko dla tego serwisu.
    pub clublog: Option<Access>,
    /// Serwer Wavelog z kluczem i profilem.
    pub wavelog: Option<Server>,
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
            .field("clublog", &self.clublog)
            .field("wavelog", &self.wavelog)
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
    clublog: String,
    /// Licznik żądań do Club Log, wspólny z kolejką wysyłki.
    pub clublog_budget: Arc<Budget>,
    #[cfg(test)]
    eqsl: String,
}

impl FetchEndpoints {
    /// Klient Club Log pod tym adresem.
    #[must_use]
    pub fn clublog<'a>(&'a self, access: &'a Access) -> ClubLogApi<'a> {
        ClubLogApi {
            base: &self.clublog,
            budget: &self.clublog_budget,
            access,
        }
    }

    #[must_use]
    pub fn official() -> Self {
        // Test, który zapomni o atrapie, trafia w zamknięty port, a nie do serwisu.
        #[cfg(test)]
        return Self::fake("http://127.0.0.1:1");
        #[cfg(not(test))]
        Self {
            lotw: lotw::LOTW_REPORT_ENDPOINT.to_string(),
            qrz: crate::cloud::qrz::QRZ_LOGBOOK_URL.to_string(),
            clublog: crate::cloud::clublog::CLUBLOG_API_URL.to_string(),
            clublog_budget: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fake(base: &str) -> Self {
        Self {
            lotw: format!("{base}/lotw"),
            qrz: format!("{base}/qrz"),
            clublog: format!("{base}/clublog"),
            clublog_budget: Arc::default(),
            eqsl: format!("{base}/eqsl"),
        }
    }

    /// Atrapa samego Club Log pod dokładnym adresem.
    #[cfg(test)]
    pub(crate) fn fake_clublog(base: &str) -> Self {
        Self {
            clublog: base.to_string(),
            ..Self::official()
        }
    }
}

/// Dlaczego pobór się nie udał. Znacznik zostaje stary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Lotw(LotwError),
    Eqsl(String),
    Qrz(QrzError),
    ClubLog(ClubLogError),
    Wavelog(WavelogError),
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
            Self::ClubLog(error) => error.msg(),
            Self::Wavelog(error) => error.msg(),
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
    /// Serwis przerwał w połowie; to, co przyszło, jest zapisane, a następny pobór zacznie dalej.
    pub partial: Option<ClubLogError>,
}

/// Raport serwisu po odczytaniu.
struct Report {
    items: Vec<RemoteConfirmation>,
    received: usize,
    /// Od kiedy pytać następnym razem; `None` zostawia poprzednią wartość.
    marker: Option<String>,
    partial: Option<ClubLogError>,
}

/// Pobiera, wpisuje do dziennika i zapisuje nowy znacznik — w tej kolejności.
pub async fn fetch(
    db: DbHandle,
    store: Arc<ConfirmStore>,
    job: FetchJob,
    endpoints: FetchEndpoints,
) -> Result<FetchDone, FetchError> {
    if job.scope.service == ConfirmService::Wavelog {
        return fetch_wavelog_confirmations(db, store, job).await;
    }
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
    if job.scope.service == ConfirmService::Qrz {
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
    Ok(match choose_since(&states, key, check, job.everything) {
        // Club Log nie ma „od kiedy”; bez miejsca do dokończenia pobiera się wszystko.
        Since::Everything(_) if job.scope.service == ConfirmService::ClubLog => {
            Since::Everything(FullReason::Asked)
        }
        since => since,
    })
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
                partial: None,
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
                partial: None,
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
                partial: None,
            })
        }
        ConfirmService::ClubLog => {
            let start = match since {
                Since::Marker(cursor) => Some(cursor.clone()),
                Since::Everything(_) => None,
            };
            let access = clublog_access(job)?;
            clublog_rows(endpoints.clublog(access), List::Matches, start).await
        }
        // Ma własną drogę: jeden odczyt daje potwierdzenia kilku serwisów.
        ConfirmService::Wavelog => Err(FetchError::Wavelog(WavelogError::Missing)),
    }
}

fn clublog_access(job: &FetchJob) -> Result<&Access, FetchError> {
    let missing = || FetchError::ClubLog(ClubLogError::Refused("-".to_string()));
    job.clublog.as_ref().ok_or_else(missing)
}

/// Najwięcej stron jednej listy Club Log (zwykła strona ma tysiąc wierszy).
const CLUBLOG_PAGES: usize = 400;
/// Tyle najwyżej pobór czeka sam na nową minutę limitu.
const SHORT_WAIT_SECS: u64 = 61;

/// Czyta listę do końca. Gdy serwis przerwie w połowie, oddaje to, co przyszło, i miejsce, od
/// którego trzeba dokończyć.
async fn clublog_rows(
    api: ClubLogApi<'_>,
    list: List,
    start: Option<String>,
) -> Result<Report, FetchError> {
    let mut report = Report {
        items: Vec::new(),
        received: 0,
        marker: None,
        partial: None,
    };
    let mut cursor = start;
    let mut restarted = false;
    for _ in 0..CLUBLOG_PAGES {
        match api.page(list, cursor.as_deref()).await {
            Ok(page) => {
                report.received += page.rows.len() + page.unreadable;
                report.items.extend(page.rows);
                let Some(next) = page.next else {
                    return Ok(report);
                };
                // Ta sama strona w kółko: serwis nie prowadzi dalej.
                if cursor.as_ref() == Some(&next) {
                    return Err(FetchError::ClubLog(ClubLogError::Shape));
                }
                cursor = Some(next);
            }
            Err(ClubLogError::Cursor) if !restarted => {
                restarted = true;
                cursor = None;
                report.items.clear();
                report.received = 0;
            }
            Err(ClubLogError::Later(secs)) if secs <= SHORT_WAIT_SECS => {
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            }
            Err(error) if !report.items.is_empty() => {
                report.marker = cursor;
                report.partial = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(FetchError::ClubLog(error)),
        }
    }
    report.marker = cursor;
    report.partial = Some(ClubLogError::Later(0));
    Ok(report)
}

/// Prośby o kartę z Club Log.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CardRequests {
    pub requests: Vec<CardRequest>,
    /// Dlaczego lista jest niepełna; `None`, gdy przyszła cała.
    pub partial: Option<ClubLogError>,
}

/// Prośby o kartę z Club Log (OQRS) razem z QSO, których dotyczą. Niczego nie zapisuje.
pub async fn fetch_card_requests(
    db: DbHandle,
    job: FetchJob,
    endpoints: FetchEndpoints,
) -> Result<CardRequests, FetchError> {
    let access = clublog_access(&job)?;
    let report = tokio::select! {
        report = clublog_rows(endpoints.clublog(access), List::Oqrs, None) => report?,
        () = stopped(&job.stop) => return Err(FetchError::Stopped),
    };
    let scope = job.scope.clone();
    let requests = db
        .read(move |db| db.card_requests(&scope, report.items))
        .await
        .map_err(|error| FetchError::Database(error.to_string()))?;
    Ok(CardRequests {
        requests,
        partial: report.partial,
    })
}

fn wavelog_error(error: WavelogError) -> FetchError {
    match error {
        WavelogError::Stopped => FetchError::Stopped,
        error => FetchError::Wavelog(error),
    }
}

fn wavelog_server(job: &FetchJob) -> Result<Server, FetchError> {
    let server = job.wavelog.clone();
    server.ok_or(FetchError::Wavelog(WavelogError::Missing))
}

/// Potwierdzenia zapisane w Wavelog. Serwer oddaje QSO po numerach, więc potwierdzenie dopisane
/// później do starego QSO nie pojawia się w przyroście i każdy pobór czyta cały profil.
async fn fetch_wavelog_confirmations(
    db: DbHandle,
    store: Arc<ConfirmStore>,
    job: FetchJob,
) -> Result<FetchDone, FetchError> {
    let server = wavelog_server(&job)?;
    let mut found: BTreeMap<ConfirmService, Vec<RemoteConfirmation>> = BTreeMap::new();
    let mut received = 0;
    let take = |page: Vec<WavelogRecord>| {
        received += page.len();
        for (service, item) in page.iter().flat_map(WavelogRecord::confirmations) {
            found.entry(service).or_default().push(item);
        }
        true
    };
    tokio::select! {
        read = server.read_log(0, &job.stop, take) => read.map_err(wavelog_error)?,
        () = stopped(&job.stop) => return Err(FetchError::Stopped),
    };
    let now = crate::cloud::scheduler::now_unix();
    blocking(move || save_wavelog(&db, &store, job, found, received, now)).await?
}

fn save_wavelog(
    db: &DbHandle,
    store: &ConfirmStore,
    job: FetchJob,
    found: BTreeMap<ConfirmService, Vec<RemoteConfirmation>>,
    received: usize,
    now: u64,
) -> Result<FetchDone, FetchError> {
    let stop = || job.stop.load(Ordering::SeqCst);
    let mut all = Applied::default();
    for (service, items) in found {
        let scope = ConfirmScope {
            service,
            ..job.scope.clone()
        };
        let applied = apply_secondhand(db, &scope, items, &stop)
            .map_err(|error| FetchError::Database(error.to_string()))?
            .ok_or(FetchError::Stopped)?;
        all.new.extend(applied.new);
        all.known += applied.known;
        all.pending.extend(applied.pending);
        merge_other_calls(&mut all.other_calls, applied.other_calls);
    }
    let witness = witness_of(db, &job.scope)?;
    store
        .put(FetchState {
            key: job.key(),
            marker: None,
            witness,
            fetched_at: now,
            last_new: all.new.len(),
            // Następny pobór i tak czyta wszystko, więc nic nie musi czekać.
            pending: Vec::new(),
            overflow: false,
            other_calls: BTreeMap::new(),
        })
        .map_err(|error| FetchError::Marker(error.to_string()))?;
    Ok(FetchDone {
        scope: job.scope,
        since: Since::Everything(FullReason::Asked),
        received,
        refused: 0,
        applied: all,
        overflow: false,
        partial: None,
    })
}

fn witness_of(db: &DbHandle, scope: &ConfirmScope) -> Result<Witness, FetchError> {
    let scope = scope.clone();
    db.read_blocking(move |db| db.confirm_witness(&scope.journal, scope.service))
        .map_err(|error| FetchError::Database(error.to_string()))
}

/// Do kiedy sięga odczyt nowych QSO z Wavelog; zapamiętywane dopiero po imporcie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewQsosMark {
    scope: ConfirmScope,
    key: MarkerKey,
    last: i64,
    unreadable: usize,
}

impl NewQsosMark {
    /// Ile QSO z serwera program nie umiał przeczytać. Znacznik stoi przed nimi, więc następny
    /// odczyt pobierze je jeszcze raz.
    #[must_use]
    pub const fn unreadable(&self) -> usize {
        self.unreadable
    }
}

/// Ile QSO „tylko tam” pokazać naraz; reszta przyjdzie następnym razem.
pub const NEW_QSOS_AT_ONCE: usize = 10_000;

/// QSO dopisane w Wavelog od ostatniego razu, porównane z dziennikiem. Niczego nie zapisuje.
pub async fn new_wavelog_qsos(
    db: DbHandle,
    store: Arc<ConfirmStore>,
    job: FetchJob,
) -> Result<(Comparison, NewQsosMark), FetchError> {
    let server = wavelog_server(&job)?;
    let key = MarkerKey {
        query: NEW_QSOS.to_string(),
        ..job.key()
    };
    let after = match since_for(&db, &store, &job, &key).await? {
        Since::Marker(marker) => marker.parse().unwrap_or(0),
        Since::Everything(_) => 0,
    };
    let mut comparer = comparer_for(&db, &job.scope).await?;
    // Dokąd wszystko dało się przeczytać; dalej znacznik nie może się przesunąć.
    let (mut sure, mut unreadable) = (after, 0);
    let take = |page: Page| {
        unreadable += page.unreadable;
        if unreadable == 0 {
            sure = page.last;
        }
        for record in page.records {
            comparer.push(record.into_qso());
        }
        comparer.unmatched() < NEW_QSOS_AT_ONCE
    };
    tokio::select! {
        read = server.read_pages(after, &job.stop, take) => read.map_err(wavelog_error)?,
        () = stopped(&job.stop) => return Err(FetchError::Stopped),
    };
    let comparison = blocking(move || comparer.finish()).await?;
    let mark = NewQsosMark {
        scope: job.scope,
        key,
        last: sure,
        unreadable,
    };
    Ok((comparison, mark))
}

/// Zapamiętuje, że QSO do `mark` są już w dzienniku.
pub fn keep_new_qsos_mark(
    db: &DbHandle,
    store: &ConfirmStore,
    mark: NewQsosMark,
) -> Result<(), FetchError> {
    let witness = witness_of(db, &mark.scope)?;
    store
        .put(FetchState {
            key: mark.key,
            marker: Some(mark.last.to_string()),
            witness,
            fetched_at: crate::cloud::scheduler::now_unix(),
            last_new: 0,
            pending: Vec::new(),
            overflow: false,
            other_calls: BTreeMap::new(),
        })
        .map_err(|error| FetchError::Marker(error.to_string()))
}

async fn comparer_for(db: &DbHandle, scope: &ConfirmScope) -> Result<Comparer, FetchError> {
    let journal = scope.journal.clone();
    let (rows, mut own_calls) = db
        .read(move |db| db.compare_rows(&journal))
        .await
        .map_err(|error| FetchError::Database(error.to_string()))?;
    own_calls.insert(scope.journal_call.trim().to_uppercase());
    Ok(Comparer::new(rows, own_calls))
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
    let mut comparer = comparer_for(&db, &job.scope).await?;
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
    let witness = witness_of(db, &job.scope)?;
    store
        .put(FetchState {
            key,
            marker: match job.scope.service {
                ConfirmService::ClubLog => report.marker,
                _ => report.marker.or(old_marker),
            },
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
        partial: report.partial,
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
