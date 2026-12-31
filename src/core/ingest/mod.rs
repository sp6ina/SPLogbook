// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Moduł potoku zapisu QSO (`core::ingest`).

pub mod adif_file;
mod enrich;
mod import;
pub mod live_uploads;
mod origin;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use crate::core::awards::{AwardsEngine, QsoAwardStatus};
use crate::core::database::history::{ChangeOutcome, RecordChange, StackEntry};
use crate::core::database::{ChangeOrigin, DbError, DbHandle, LogDatabase, is_identity_conflict};
use crate::core::entry_command::is_not_a_callsign;
use crate::core::events::{AppEvent, EventBus};
use crate::core::i18n::{Language, Msg, key};
use crate::core::log_cells::{BulkPlan, CellField, check_band, plan_bulk, recount_station};
use crate::core::own_station::CurrentStation;
use crate::core::prefix::PrefixMatcher;
use crate::core::qso::{QsoIssue, QsoRecord, QsoWarning};
use crate::core::qso_change::OnConflict;
use crate::core::scp::ScpEngine;

use self::enrich::{
    apply_prefix_info, canonical_band, normalize_new_confirmations, normalize_qso_fields,
};
pub use self::import::{ChunkedImport, IMPORT_CHUNK, ImportEnd, ImportOptions, ImportReport};
use self::live_uploads::LiveUploads;
pub use self::origin::{IngestPolicy, PostEffects, QsoOrigin, ValidationMode};

/// Błąd domenowego potoku zapisu QSO (`core::ingest`).
#[derive(Debug)]
pub enum IngestError {
    EmptyCallsign,
    Invalid(QsoIssue),
    Duplicate,
    Storage(DbError),
}

impl IngestError {
    /// Zwraca komunikat błędu przeznaczony do lokalizacji w warstwie prezentacji.
    pub fn msg(&self) -> Msg {
        match self {
            Self::EmptyCallsign => Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN),
            Self::Invalid(issue) => issue.msg(),
            Self::Duplicate => Msg::new(key::MSG_QSO_DUPLICATE),
            Self::Storage(error) => Msg::new(key::MSG_QSO_SAVE_FAILED).arg("error", error),
        }
    }
}

impl std::fmt::Display for IngestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg().text(Language::En))
    }
}

impl std::error::Error for IngestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::EmptyCallsign | Self::Duplicate => None,
            Self::Invalid(issue) => Some(issue),
            Self::Storage(error) => Some(error),
        }
    }
}

/// Wynik pomyślnego zapisu pojedynczego QSO w potoku domenowym.
#[derive(Debug, Clone, PartialEq)]
pub struct IngestOutcome {
    pub origin: QsoOrigin,
    pub qso: QsoRecord,
    pub warnings: Vec<QsoWarning>,
    pub advisory_issue: Option<QsoIssue>,
    /// Co QSO wniosło do dyplomów, według dziennika sprzed zapisu.
    pub award_status: QsoAwardStatus,
    pub effects: PostEffects,
}

/// Poprawia i sprawdza QSO zmienione w oknie edycji, w tabeli albo zbiorczo; `before` to stan
/// sprzed zmiany.
fn finish_edit(
    prefixes: &PrefixMatcher,
    before: &QsoRecord,
    qso: &mut QsoRecord,
) -> Result<(), QsoIssue> {
    normalize_qso_fields(qso);
    if qso.band != before.band {
        canonical_band(qso);
    }
    if qso.callsign != before.callsign && is_not_a_callsign(&qso.callsign) {
        return Err(QsoIssue::CallsignChars(qso.callsign.clone()));
    }
    recount_station(before, qso, &|call| prefixes.lookup(call));
    if qso.dxcc.is_none()
        && let Some(info) = prefixes.lookup(&qso.callsign)
    {
        apply_prefix_info(qso, &info);
    }
    check_band(before, qso)?;
    qso.validate()
}

/// Synchroniczna usługa domenowa obsługująca walidację, wzbogacenie i zapis QSO.
#[derive(Clone)]
pub struct QsoIngestor {
    db: DbHandle,
    /// Odbiorca `QsoDelta` silnika dyplomów (`v1.5.0` #6): każdy zatwierdzony zapis przez ten
    /// `DbHandle` (ingest, import, API, sync, GUI) zmienia liczniki przy `COMMIT`.
    awards_sink: Arc<crate::core::awards::sink::AwardsSink>,
    scp: Arc<Mutex<ScpEngine>>,
    prefixes: Arc<PrefixMatcher>,
    events: EventBus,
    live_uploads: LiveUploads,
    station: CurrentStation,
}

/// Chwila zapisu (sekundy uniksowe) dla kolejki wysyłki.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl QsoIngestor {
    /// Tworzy nową instancję `QsoIngestor` ze współdzielonymi uchwytami serwisów domenowych.
    pub fn new(
        db: DbHandle,
        awards: Arc<Mutex<AwardsEngine>>,
        scp: Arc<Mutex<ScpEngine>>,
        prefixes: Arc<PrefixMatcher>,
        events: EventBus,
    ) -> Self {
        let awards_sink = crate::core::awards::sink::AwardsSink::attach(&db.delta_hub(), awards);
        Self {
            db,
            awards_sink,
            scp,
            prefixes,
            events,
            live_uploads: LiveUploads::default(),
            station: CurrentStation::default(),
        }
    }

    /// Serwisy, do których QSO idzie zaraz po zapisie.
    #[must_use]
    pub fn live_uploads(&self) -> &LiveUploads {
        &self.live_uploads
    }

    /// Dane stacji, które dostaje nowe QSO.
    #[must_use]
    pub fn station(&self) -> &CurrentStation {
        &self.station
    }

    /// Odbiorca delt silnika dyplomów (przebudowa w `log-load`, `v1.5.0` #6).
    #[must_use]
    pub fn awards_sink(&self) -> &Arc<crate::core::awards::sink::AwardsSink> {
        &self.awards_sink
    }

    /// Uchwyt bazy dziennika (`v1.5.0` #3: zapisy przez wątek-pisarz, odczyty z puli).
    pub fn db(&self) -> &DbHandle {
        &self.db
    }

    /// Przetwarza i zapisuje pojedyncze QSO zgodnie z polityką dla wskazanego źródła (`origin`).
    ///
    /// Kolejność kroków:
    /// 1. Bezpieczna normalizacja domenowa pól rekordu (`normalize_qso_fields`):
    ///    - `callsign`: trim + uppercase,
    ///    - `mode`: trim + uppercase,
    ///    - `band`: wyznaczenie z częstotliwości (`freq`), jeśli pole jest puste i częstotliwość dostępna,
    ///    - format `qso_date` oraz `time_on` / `time_off`: usunięcie separatorów bez generowania nowych wartości.
    /// 2. Weryfikacja niepustego znaku wywoławczego (`EmptyCallsign`).
    /// 3. Wzbogacenie DXCC/kraju/kontynentu/stref z `PrefixMatcher`, wyłącznie gdy `qso.dxcc.is_none()`.
    /// 4. Walidacja twarda (`Reject`) lub doradcza (`Advisory`) według polityki źródła.
    /// 5. Wyznaczenie ostrzeżeń miękkich (`warnings()`).
    /// 6. Opcjonalne pomijanie duplikatów według tożsamości `QsoIdentity` (`skip_duplicates`).
    /// 7. Wpisanie własnego znaku i operatora, gdy QSO ich nie ma (nie dla QSO z innej stacji
    ///    w sieci), i zapis rekordu w `LogDatabase` i nadanie `qso.id`.
    /// 8. Publikacja zdarzenia `AppEvent::QsoLogged` na `EventBus`.
    /// 9. Rejestracja rekordu w `AwardsEngine`.
    /// 10. Dodanie znaku wywoławczego do `ScpEngine`.
    /// 11. Zwrócenie `IngestOutcome` z flagami `PostEffects` wynikającymi z polityki źródła.
    pub fn ingest(
        &self,
        mut qso: QsoRecord,
        origin: QsoOrigin,
    ) -> Result<IngestOutcome, IngestError> {
        normalize_qso_fields(&mut qso);
        canonical_band(&mut qso);
        normalize_new_confirmations(&mut qso);

        if qso.callsign.is_empty() {
            return Err(IngestError::EmptyCallsign);
        }
        // Ostatnia zapora wpisu ręcznego i REST: polecenie albo liczba z pola znaku to nie znak.
        if matches!(
            origin,
            QsoOrigin::Form | QsoOrigin::PaperLog | QsoOrigin::Contest | QsoOrigin::RestApi
        ) && is_not_a_callsign(&qso.callsign)
        {
            return Err(IngestError::Invalid(QsoIssue::CallsignChars(qso.callsign)));
        }

        if qso.dxcc.is_none()
            && let Some(info) = self.prefixes.lookup(&qso.callsign)
        {
            apply_prefix_info(&mut qso, &info);
        }

        let policy = origin.policy();
        let advisory_issue = match qso.validate() {
            Ok(()) => None,
            Err(issue) => match policy.validation {
                ValidationMode::Reject => return Err(IngestError::Invalid(issue)),
                ValidationMode::Advisory => Some(issue),
            },
        };

        let warnings = qso.warnings();

        // Sprawdzenie tożsamości i zapis w jednym zadaniu pisarza (atomowo, jak pod jedną
        // blokadą przed `v1.5.0` #3).
        let skip_duplicates = policy.skip_duplicates;
        let change = origin.change_origin();
        let uploads = if policy.effects.enqueue_uploads {
            self.live_uploads.enabled()
        } else {
            Vec::new()
        };
        let award_status = self
            .awards_sink
            .engine()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .status_of(&qso);
        let (live, targets) = (self.live_uploads.clone(), uploads.clone());
        let station = origin.is_own_station().then(|| self.station.get());
        let (mut qso, stored) = self
            .db
            .write_blocking(move |db| {
                if let Some(station) = &station {
                    let journal = qso.journal_id.as_deref().unwrap_or("DEFAULT");
                    let mut journal = db.get_journal(journal)?;
                    // Znak w wierszu dziennika, który czeka na odpowiedź, nie jest pewny.
                    if let Some(journal) = &mut journal
                        && let Some(call) = db.open_calls().current_call(&journal.id)
                    {
                        journal.station_callsign = call;
                    }
                    station.stamp(&mut qso, journal.as_ref());
                }
                if skip_duplicates {
                    let journal_id = qso.journal_id.as_deref().unwrap_or("DEFAULT");
                    let identity = qso.identity();
                    if identity.is_complete() && db.has_identity(journal_id, &identity)? {
                        return Ok((qso, Stored::Duplicate));
                    }
                }
                // QSO i jego pozycje w kolejkach wysyłki to jedna transakcja.
                let saved = db.with_origin(change, |db| {
                    let tx = db.write_tx()?;
                    let id = db.insert_qso(&qso)?;
                    live.enqueue(db, id, &targets)?;
                    tx.commit().map(|_| id)
                });
                let stored = match saved {
                    Ok(id) => Stored::Id(id),
                    Err(err) if is_identity_conflict(&err) => Stored::Duplicate,
                    Err(err) => return Err(err),
                };
                Ok((qso, stored))
            })
            .map_err(IngestError::Storage)?;
        let Stored::Id(id) = stored else {
            return Err(IngestError::Duplicate);
        };
        qso.id = Some(id);

        self.publish_qso_updated(&qso);
        self.live_uploads.wake(&uploads);

        // Dyplomy zmieniła już delta `QsoDelta` przy `COMMIT` (`AwardsSink`, `v1.5.0` #6).
        self.insert_scp(&qso);

        Ok(IngestOutcome {
            origin,
            qso,
            warnings,
            advisory_issue,
            award_status,
            effects: policy.effects,
        })
    }

    /// Bezpiecznie aktualizuje istniejące QSO (np. z GUI lub REST API PUT):
    /// normalizuje pola rekordu, waliduje dane w trybie twardym (Reject),
    /// opcjonalnie wzbogaca DXCC, zapisuje w bazie i aktualizuje silnik dyplomów AwardsEngine
    /// oraz ScpEngine.
    ///
    /// Zwraca:
    /// - `Ok(Some(qso))` po pomyślnej aktualizacji,
    /// - `Ok(None)`, jeśli rekord o wskazanym ID nie istnieje w bazie,
    /// - `Err(IngestError)` w przypadku błędów walidacji lub operacji bazodanowych.
    ///
    /// Aktualizuje istniejący rekord QSO w wybranym profilu/dzienniku. To droga REST `PUT`: cały
    /// rekord zastępuje poprzedni; okna programu zmieniają pola przez [`Self::edit_records`].
    ///
    /// Zapewnia pełną izolację wielodziennikową (DATA-004, DATA-005):
    /// - Sprawdza czy rekord o wskazanym ID należy do wskazanego journal_id;
    /// - Utrzymuje spójność journal_id w aktualizowanym rekordzie;
    /// - Przebudowuje AwardsEngine wyłącznie w kontekście wskazanego dziennika;
    /// - Aktualizuje ScpEngine;
    /// - Emituje zdarzenie AppEvent::QsoLogged po zatwierdzeniu.
    pub fn update_existing_scoped(
        &self,
        id: i64,
        journal_id: &str,
        qso: QsoRecord,
    ) -> Result<Option<QsoRecord>, IngestError> {
        // `v1.5.0` #6: bez odczytu całego dziennika — dyplomy zmienia delta `Updated` przy
        // `COMMIT` (O(1)–O(log N)), więc `QsoLogged` z `finish_update` idzie po nowym stanie.
        let Some(qso) = self.store_update_scoped(id, journal_id, qso)? else {
            return Ok(None);
        };

        self.insert_scp(&qso);
        self.publish_qso_updated(&qso);
        Ok(Some(qso))
    }

    /// Zmienia pola QSO z okien programu: tylko te z `records`, na świeżym rekordzie w transakcji
    /// pisarza (`v1.6.0` #2, `2B`). Rekord po zmianie przechodzi tę samą normalizację i kontrolę
    /// co nowe QSO. Wszystko albo nic.
    ///
    /// Zdarzenie `AppEvent::QsoLogged` publikuje wywołujący ([`Self::publish_qso_updated`]), gdy
    /// widok dziennika ma już nowy stan (audyt MED-08).
    pub fn edit_records(
        &self,
        journal_id: &str,
        records: Vec<RecordChange>,
        on_conflict: OnConflict,
        origin: ChangeOrigin,
    ) -> Result<ChangeOutcome, IngestError> {
        let (journal, prefixes) = (journal_id.to_string(), Arc::clone(&self.prefixes));
        self.change_log(move |db| {
            db.with_origin(origin, |db| {
                db.change_records(&journal, &records, on_conflict, &|before, qso| {
                    finish_edit(&prefixes, before, qso)
                })
            })
        })
    }

    /// Podgląd zmiany pola `field` w QSO `ids`: co się zmieni, a co i dlaczego nie. Niczego nie
    /// zapisuje. Dla pól tożsamości czyta cały dziennik, więc nie z wątku GUI.
    pub fn plan_bulk_edit(
        &self,
        journal_id: &str,
        ids: Vec<i64>,
        field: CellField,
        text: &str,
    ) -> Result<BulkPlan, DbError> {
        let journal = journal_id.to_string();
        let (records, taken) = self.db.read_blocking(move |db| {
            let records = db.qsos_with_extras_by_ids(&journal, &ids)?;
            let taken = if field.is_identity() {
                db.existing_identities(&journal)?
            } else {
                HashSet::new()
            };
            Ok((records, taken))
        })?;
        Ok(plan_bulk(records, field, text, taken, &|before, qso| {
            finish_edit(&self.prefixes, before, qso)
        }))
    }

    /// Cofa (`undo`) albo ponawia działanie operatora z historii dziennika.
    pub fn reverse_action(
        &self,
        journal_id: &str,
        entry: StackEntry,
        undo: bool,
        on_conflict: OnConflict,
    ) -> Result<ChangeOutcome, IngestError> {
        let journal = journal_id.to_string();
        self.change_log(move |db| db.reverse_action(&journal, entry, undo, on_conflict))
    }

    /// Przywraca wersję QSO z wiersza historii `seq`: po zmianie (`after`) albo sprzed niej.
    pub fn restore_version(
        &self,
        journal_id: &str,
        seq: i64,
        after: bool,
    ) -> Result<ChangeOutcome, IngestError> {
        let journal = journal_id.to_string();
        self.change_log(move |db| db.restore_version(&journal, seq, after))
    }

    /// Zmiana w zadaniu pisarza; znaki zmienionych QSO trafiają do SCP.
    fn change_log(
        &self,
        change: impl FnOnce(&LogDatabase) -> rusqlite::Result<ChangeOutcome> + Send + 'static,
    ) -> Result<ChangeOutcome, IngestError> {
        let outcome = self.db.write_blocking(move |db| change(db));
        let outcome = outcome.map_err(IngestError::Storage)?;
        if let ChangeOutcome::Done(done) = &outcome {
            for qso in done.changes.iter().filter_map(|change| change.after()) {
                self.insert_scp(qso);
            }
        }
        Ok(outcome)
    }

    /// Publikuje `AppEvent::QsoLogged` dla zmienionego rekordu, gdy stany pochodne są już nowe.
    pub fn publish_qso_updated(&self, qso: &QsoRecord) {
        self.events.publish(AppEvent::QsoLogged {
            callsign: qso.callsign.clone(),
            band: qso.band.clone(),
            mode: qso.mode.clone(),
            frequency_hz: (qso.freq.unwrap_or(0.0) * 1_000_000.0) as u64,
            time_utc: qso.time_on.clone(),
        });
    }

    /// Normalizuje, waliduje i zapisuje zmieniony rekord w zakresie dziennika.
    fn store_update_scoped(
        &self,
        id: i64,
        journal_id: &str,
        mut qso: QsoRecord,
    ) -> Result<Option<QsoRecord>, IngestError> {
        normalize_qso_fields(&mut qso);

        if qso.callsign.is_empty() {
            return Err(IngestError::EmptyCallsign);
        }

        if qso.dxcc.is_none()
            && let Some(info) = self.prefixes.lookup(&qso.callsign)
        {
            apply_prefix_info(&mut qso, &info);
        }

        qso.journal_id = Some(journal_id.to_string());
        qso.validate().map_err(IngestError::Invalid)?;

        // Odczyt i zapis w jednym zadaniu pisarza (jak pod jedną blokadą przed `v1.5.0` #3).
        let journal = journal_id.to_string();
        let (mut qso, stored) = self
            .db
            .write_blocking(move |db| {
                let Some(before) = db.get_qso_by_id_scoped(id, &journal)? else {
                    return Ok((qso, Stored::Missing));
                };
                // Klient, który nie zna tych pól, nie może skasować znaku, którym zrobiono QSO.
                // Pusty tekst kasuje je jawnie.
                if !qso.callsign.eq_ignore_ascii_case(before.callsign.trim())
                    && is_not_a_callsign(&qso.callsign)
                {
                    return Ok((qso, Stored::NotACallsign));
                }
                qso.station_callsign = qso.station_callsign.or(before.station_callsign);
                qso.operator = qso.operator.or(before.operator);
                let stored = match db.with_origin(ChangeOrigin::Api, |db| {
                    db.update_qso_scoped(id, &journal, &qso)
                }) {
                    Ok(true) => Stored::Id(id),
                    Ok(false) => Stored::Missing,
                    Err(err) if is_identity_conflict(&err) => Stored::Duplicate,
                    Err(err) => return Err(err),
                };
                Ok((qso, stored))
            })
            .map_err(IngestError::Storage)?;
        match stored {
            Stored::Id(id) => {
                qso.id = Some(id);
                Ok(Some(qso))
            }
            Stored::Missing => Ok(None),
            Stored::Duplicate => Err(IngestError::Duplicate),
            Stored::NotACallsign => {
                Err(IngestError::Invalid(QsoIssue::CallsignChars(qso.callsign)))
            }
        }
    }

    fn insert_scp(&self, qso: &QsoRecord) {
        // Stacja LAN albo program cyfrowy może przysłać słowo, które nie jest znakiem.
        if is_not_a_callsign(&qso.callsign) {
            return;
        }
        let mut scp = self.scp.lock().unwrap_or_else(PoisonError::into_inner);
        scp.insert(&qso.callsign);
    }

    /// Aktualizuje istniejący rekord QSO w domyślnym lub wskazanym w rekordzie dzienniku
    pub fn update_existing(
        &self,
        id: i64,
        qso: QsoRecord,
    ) -> Result<Option<QsoRecord>, IngestError> {
        let journal_id = qso
            .journal_id
            .clone()
            .unwrap_or_else(|| "DEFAULT".to_string());
        self.update_existing_scoped(id, &journal_id, qso)
    }

    /// Odbudowuje stany pochodne (AwardsEngine oraz ScpEngine) bezpośrednio z bazy danych SQLite,
    /// która stanowi autorytatywne źródło prawdy (Single Source of Truth, ARCH-002).
    ///
    /// W razie awarii procesu, restartu aplikacji lub wykrycia rozbieżności pamięciowej,
    /// wywołanie tej metody przywraca 100% deterministyczną spójność stanów pochodnych
    /// bez konieczności ponownego przetwarzania zdarzeń.
    ///
    /// Stan pochodny dotyczy wyłącznie wskazanego dziennika (DATA-005, STAGE-V141 #2): dyplomy
    /// powstają z jego QSO, a SCP z jego unikalnych znaków (jedno zapytanie `DISTINCT` zamiast
    /// wstawiania znaku każdego QSO). Inne dzienniki nie przeciekają do podpowiedzi ani dyplomów.
    pub fn rebuild_derived_state(&self, journal_id: &str) -> Result<(), IngestError> {
        // `v1.5.0` #6: dyplomy z wąskiego strumienia w jednej migawce (bez `Vec<QsoRecord>`),
        // z deltami zatwierdzonymi w trakcie (`seq > S`); SCP z `DISTINCT` znaków dziennika.
        self.awards_sink.begin_rebuild();
        let journal = journal_id.to_string();
        let built = self
            .db
            .read_blocking(move |db| {
                db.read_snapshot(|db| {
                    let built = AwardsEngine::build_from_db(db, &journal, &|| false)?;
                    let calls = db.get_all_distinct_callsigns_for_journal(&journal)?;
                    Ok((built, calls))
                })
            })
            .map_err(IngestError::Storage);
        let (built, calls) = match built {
            Ok(done) => done,
            Err(e) => {
                self.awards_sink.abort_rebuild();
                return Err(e);
            }
        };
        if let Some((seq, engine)) = built
            && self.awards_sink.finish_rebuild(engine, seq).is_err()
        {
            log::warn!("awards rebuild buffer overflowed; rebuilding again");
            return self.rebuild_derived_state(journal_id);
        }

        {
            let mut scp = self.scp.lock().unwrap_or_else(PoisonError::into_inner);
            scp.clear();
            for call in &calls {
                scp.insert(call);
            }
        }

        Ok(())
    }
}

/// Wynik zapisu rekordu w zadaniu pisarza.
enum Stored {
    Id(i64),
    Duplicate,
    Missing,
    NotACallsign,
}

#[cfg(test)]
mod entering_tests;
#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use tokio::sync::broadcast;
    use tokio::sync::broadcast::error::TryRecvError;

    use super::{IngestError, QsoIngestor, QsoOrigin};
    use crate::core::awards::AwardsEngine;
    use crate::core::database::ChangeOrigin;
    use crate::core::database::history::{ChangeOutcome, RecordChange, Refusal};
    use crate::core::database::{Journal, LogDatabase};
    use crate::core::events::{AppEvent, EventBus};
    use crate::core::prefix::PrefixMatcher;
    use crate::core::qso::{QsoIssue, QsoRecord, QsoWarning, TimeField, TimePart};
    use crate::core::qso_change::{OnConflict, diff};
    use crate::core::scp::ScpEngine;

    pub(super) struct TestFixture {
        pub(super) ingestor: QsoIngestor,
        pub(super) events_rx: broadcast::Receiver<AppEvent>,
    }

    impl TestFixture {
        pub(super) fn new() -> Self {
            Self::with_prefixes(build_test_prefix_matcher())
        }

        fn with_prefixes(prefixes: PrefixMatcher) -> Self {
            let db = match LogDatabase::open_in_memory() {
                Ok(db) => Arc::new(Mutex::new(db)),
                Err(e) => panic!("failed to open in-memory LogDatabase: {e}"),
            };
            let awards = Arc::new(Mutex::new(AwardsEngine::new()));
            let scp = Arc::new(Mutex::new(ScpEngine::new()));
            let prefixes = Arc::new(prefixes);
            let events = EventBus::new(16);
            let events_rx = events.subscribe();
            let ingestor = QsoIngestor::new(
                crate::core::database::DbHandle::new(db),
                awards,
                scp,
                prefixes,
                events,
            );
            Self {
                ingestor,
                events_rx,
            }
        }

        pub(super) fn count_qsos(&self) -> usize {
            let db = self
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match db.count_all() {
                Ok(n) => n,
                Err(e) => panic!("count_all failed: {e}"),
            }
        }

        pub(super) fn get_qso(&self, id: i64) -> Option<QsoRecord> {
            let db = self
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match db.get_qso_by_id(id) {
                Ok(qso) => qso,
                Err(e) => panic!("get_qso_by_id failed: {e}"),
            }
        }

        pub(super) fn create_journal(&self, id: &str) {
            let db = self
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let journal = Journal {
                id: id.to_string(),
                name: format!("Test Journal {id}"),
                is_default: false,
                ..Journal::default()
            };
            if let Err(e) = db.create_journal(&journal) {
                panic!("create_journal({id}) failed: {e}");
            }
        }

        pub(super) fn qsos_for_journal(&self, journal_id: &str) -> Vec<QsoRecord> {
            let db = self
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match db.get_recent_qsos_for_journal(journal_id, 1000) {
                Ok(qsos) => qsos,
                Err(e) => panic!("get_recent_qsos_for_journal({journal_id}) failed: {e}"),
            }
        }
    }

    fn build_test_prefix_matcher() -> PrefixMatcher {
        let dir = match tempfile::tempdir() {
            Ok(d) => d,
            Err(e) => panic!("failed to create tempdir for prefix matcher: {e}"),
        };
        let dat = "\
Poland:                   15:  28:  EU:   51.10:   -17.00:    -1.0:  SP:
    SP,=SP6INA;
United States:             5:   8:  NA:   42.00:    71.00:    -5.0:  K:
    K,=K1ABC;
";
        let csv = "\
SP,Poland,269,EU,15,28,51.10,-17.00,-1.0,SP =SP6INA;
K,United States,291,NA,5,8,42.00,71.00,-5.0,K =K1ABC;
";
        if let Err(e) = std::fs::write(dir.path().join("cty.dat"), dat) {
            panic!("failed to write synthetic cty.dat: {e}");
        }
        if let Err(e) = std::fs::write(dir.path().join("cty.csv"), csv) {
            panic!("failed to write synthetic cty.csv: {e}");
        }
        match PrefixMatcher::load_from_country_files(
            &dir.path().join("cty.dat"),
            Some(&dir.path().join("cty.csv")),
        ) {
            Ok((matcher, _)) => matcher,
            Err(e) => panic!("failed to load PrefixMatcher from country files: {e}"),
        }
    }

    pub(super) fn sample_valid_qso(callsign: &str) -> QsoRecord {
        let mut qso = QsoRecord::new(callsign, "20m", "CW");
        qso.qso_date = "20261013".to_string();
        qso.time_on = "123456".to_string();
        qso.freq = Some(14.025);
        qso.journal_id = Some("DEFAULT".to_string());
        qso
    }

    /// v1.5.0 #3 (O8): sprawdzenie tożsamości i zapis są jednym zadaniem pisarza `DbHandle`,
    /// więc równoległe zapisy tego samego QSO dają dokładnie jeden rekord.
    #[test]
    fn v150_db_handle_concurrent_ingest_of_one_qso_stores_it_once() {
        let fixture = TestFixture::new();
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let ingestor = fixture.ingestor.clone();
                std::thread::spawn(move || {
                    ingestor.ingest(sample_valid_qso("SP6INA"), QsoOrigin::Form)
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        let stored = results.iter().filter(|r| r.is_ok()).count();
        let duplicates = results
            .iter()
            .filter(|r| matches!(r, Err(IngestError::Duplicate)))
            .count();
        assert_eq!((stored, duplicates), (1, 7), "{results:?}");
        assert_eq!(fixture.count_qsos(), 1);
    }

    #[test]
    fn ingest_persists_and_registers_everywhere() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.iota = Some("BAD-IOTA".to_string());

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected successful ingest, got error: {e}"),
        };

        let Some(id) = outcome.qso.id else {
            panic!("expected qso.id to be assigned after insert");
        };
        assert!(id > 0);
        assert_eq!(outcome.origin, QsoOrigin::Form);
        assert_eq!(outcome.advisory_issue, None);
        assert_eq!(
            outcome.warnings,
            vec![QsoWarning::Iota("BAD-IOTA".to_string())]
        );

        assert_eq!(fixture.count_qsos(), 1);
        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database for id={id}");
        };
        assert_eq!(stored.id, Some(id));
        assert_eq!(stored.callsign, "SP6INA");
        assert_eq!(stored.dxcc, Some(269));
        assert_eq!(stored.country.as_deref(), Some("Poland"));
        assert_eq!(stored.continent.as_deref(), Some("EU"));
        assert_eq!(stored.cqz, Some(15));
        assert_eq!(stored.ituz, Some(28));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
            assert!(awards.worked_dxcc_all().contains(&269));
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.search("SP6INA", 5), vec!["SP6INA".to_string()]);
        }

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged {
                callsign,
                band,
                mode,
                frequency_hz,
                time_utc,
            }) => {
                assert_eq!(callsign, "SP6INA");
                assert_eq!(band, "20m");
                assert_eq!(mode, "CW");
                assert_eq!(frequency_hz, 14_025_000);
                assert_eq!(time_utc, "123456");
            }
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }
    }

    #[test]
    fn ingest_rejects_invalid_for_form_and_stores_nothing() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.band = String::new();
        qso.freq = None;

        let result = fixture.ingestor.ingest(qso, QsoOrigin::Form);
        match result {
            Err(IngestError::Invalid(QsoIssue::EmptyBand)) => {}
            other => panic!("expected Err(IngestError::Invalid(EmptyBand)), got {other:?}"),
        }

        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
            assert_eq!(awards.worked_dxcc_all().len(), 0);
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }
    }

    #[test]
    fn ingest_advisory_stores_invalid_record_and_reports_issue() {
        let mut fixture = TestFixture::new();
        let qso = sample_valid_qso("<PA3XYZ>");

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::WsjtX) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected advisory ingest to succeed, got error: {e}"),
        };

        assert_eq!(outcome.origin, QsoOrigin::WsjtX);
        assert_eq!(
            outcome.advisory_issue,
            Some(QsoIssue::CallsignChars("<PA3XYZ>".to_string()))
        );
        let Some(id) = outcome.qso.id else {
            panic!("expected advisory record to have assigned id");
        };
        assert!(id > 0);
        assert_eq!(fixture.count_qsos(), 1);

        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.callsign, "<PA3XYZ>");

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged { callsign, .. }) => {
                assert_eq!(callsign, "<PA3XYZ>");
            }
            other => panic!("expected AppEvent::QsoLogged for advisory ingest, got {other:?}"),
        }

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "<PA3XYZ>".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.search("<PA3XYZ>", 5), vec!["<PA3XYZ>".to_string()]);
        }
    }

    #[test]
    fn ingest_empty_callsign() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("   ");
        // Ustaw również puste pasmo i brak częstotliwości — gdyby potok przeszedł do validate(),
        // albo wywołał zapis, wynik byłby inny niż EmptyCallsign.
        qso.band = String::new();
        qso.freq = None;

        let result = fixture.ingestor.ingest(qso, QsoOrigin::WsjtX);
        assert!(
            matches!(result, Err(IngestError::EmptyCallsign)),
            "expected Err(IngestError::EmptyCallsign), got {result:?}"
        );

        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }
    }

    #[test]
    fn ingest_storage_error_has_no_side_effects() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.journal_id = Some("NIE_ISTNIEJE".to_string());

        let result = fixture.ingestor.ingest(qso, QsoOrigin::Form);
        match result {
            Err(ref ingest_err @ IngestError::Storage(ref err)) => {
                assert!(std::error::Error::source(ingest_err).is_some());
                assert_ne!(err.to_string(), "");
            }
            other => panic!("expected Err(IngestError::Storage(_)) on FK violation, got {other:?}"),
        }

        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
            assert_eq!(awards.worked_dxcc_all().len(), 0);
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }
    }

    #[test]
    fn ingest_enrichment_fills_only_missing_valid_values() {
        let fixture = TestFixture::new();

        // 1. Wszystkie pola DXCC brakujące -> uzupełnione wartościami > 0 / niepustymi.
        let qso_missing = sample_valid_qso("SP6INA");
        let outcome_missing = match fixture.ingestor.ingest(qso_missing, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("unexpected error for SP6INA: {e}"),
        };
        assert_eq!(outcome_missing.qso.dxcc, Some(269));
        assert_eq!(outcome_missing.qso.country.as_deref(), Some("Poland"));
        assert_eq!(outcome_missing.qso.continent.as_deref(), Some("EU"));
        assert_eq!(outcome_missing.qso.cqz, Some(15));
        assert_eq!(outcome_missing.qso.ituz, Some(28));

        // 2. Istniejące dxcc (Some(230)) -> brak wywołania wzbogacania i brak nadpisania pól.
        let mut qso_preset_dxcc = sample_valid_qso("SP6INA");
        qso_preset_dxcc.time_on = "124500".to_string();
        qso_preset_dxcc.dxcc = Some(230);
        qso_preset_dxcc.country = Some("Germany".to_string());
        qso_preset_dxcc.continent = Some("AF".to_string());
        qso_preset_dxcc.cqz = Some(14);
        qso_preset_dxcc.ituz = Some(27);

        let outcome_preset = match fixture.ingestor.ingest(qso_preset_dxcc, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("unexpected error for preset dxcc: {e}"),
        };
        assert_eq!(outcome_preset.qso.dxcc, Some(230));
        assert_eq!(outcome_preset.qso.country.as_deref(), Some("Germany"));
        assert_eq!(outcome_preset.qso.continent.as_deref(), Some("AF"));
        assert_eq!(outcome_preset.qso.cqz, Some(14));
        assert_eq!(outcome_preset.qso.ituz, Some(27));

        // 3. Brak dxcc, ale część pozostałych pól już ustawiona (lub puste napisy):
        // uzupełniane wyłącznie brakujące/puste pola, istniejące poprawne zachowane.
        let mut qso_partial = sample_valid_qso("K1ABC");
        qso_partial.dxcc = None;
        qso_partial.country = Some("Custom USA".to_string());
        qso_partial.continent = Some("   ".to_string());
        qso_partial.cqz = Some(4);
        qso_partial.ituz = None;

        let outcome_partial = match fixture.ingestor.ingest(qso_partial, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("unexpected error for partial enrichment: {e}"),
        };
        assert_eq!(outcome_partial.qso.dxcc, Some(291));
        assert_eq!(outcome_partial.qso.country.as_deref(), Some("Custom USA"));
        assert_eq!(outcome_partial.qso.continent.as_deref(), Some("NA"));
        assert_eq!(outcome_partial.qso.cqz, Some(4));
        assert_eq!(outcome_partial.qso.ituz, Some(8));

        // 4. Lookup zwraca dxcc = 0, cqz = 0, ituz = 0 oraz puste country/continent:
        // żadna z tych niepoprawnych wartości nie zostaje zapisana.
        let qso_zero = sample_valid_qso("ZERO1AA");
        let outcome_zero = match fixture.ingestor.ingest(qso_zero, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("unexpected error for ZERO1AA: {e}"),
        };
        assert_eq!(outcome_zero.qso.dxcc, None);
        assert_eq!(outcome_zero.qso.country, None);
        assert_eq!(outcome_zero.qso.continent, None);
        assert_eq!(outcome_zero.qso.cqz, None);
        assert_eq!(outcome_zero.qso.ituz, None);
    }

    #[test]
    fn ingest_publishes_event_once_with_expected_payload() {
        let mut fixture = TestFixture::new();
        let mut qso = QsoRecord::new("SP6INA", "40m", "SSB");
        qso.qso_date = "20261013".to_string();
        qso.time_on = "184512".to_string();
        qso.freq = Some(7.155);
        qso.journal_id = Some("DEFAULT".to_string());

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected successful ingest, got error: {e}"),
        };
        assert!(outcome.qso.id.is_some());

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged {
                callsign,
                band,
                mode,
                frequency_hz,
                time_utc,
            }) => {
                assert_eq!(callsign, "SP6INA");
                assert_eq!(band, "40m");
                assert_eq!(mode, "SSB");
                assert_eq!(frequency_hz, 7_155_000);
                assert_eq!(time_utc, "184512");
            }
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }

        assert!(
            matches!(fixture.events_rx.try_recv(), Err(TryRecvError::Empty)),
            "expected exactly one event to be published"
        );
    }

    /// Kolejność kroków ingestu (`v1.5.0` #6): zapis z deltą dyplomów przy `COMMIT` →
    /// `QsoLogged` → SCP. W chwili zdarzenia rekord jest w bazie, blokada pisarza zwolniona i
    /// dyplomy już go znają (MED-08), a SCP jeszcze nie.
    #[test]
    fn ingest_runs_steps_in_legacy_order() {
        let mut fixture = TestFixture::new();
        let qso = sample_valid_qso("SP6INA");
        let ingestor_for_thread = fixture.ingestor.clone();

        // Krok A: blokada pisarza — bez zapisu nie ma zdarzenia.
        let db_guard = fixture
            .ingestor
            .db
            .legacy_writer()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let handle = std::thread::spawn(move || ingestor_for_thread.ingest(qso, QsoOrigin::Form));

        std::thread::sleep(Duration::from_millis(30));
        assert!(
            matches!(fixture.events_rx.try_recv(), Err(TryRecvError::Empty)),
            "event must not be published before database insert completes"
        );

        // Krok B: SCP zajęte — ingest zatrzyma się po zdarzeniu, przed SCP.
        let scp_guard = fixture
            .ingestor
            .scp
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        drop(db_guard);

        let deadline = Instant::now() + Duration::from_secs(2);
        let logged_event = loop {
            match fixture.events_rx.try_recv() {
                Ok(ev) => break ev,
                Err(TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "timed out waiting for QsoLogged");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(other) => panic!("unexpected broadcast receive error: {other}"),
            }
        };
        match logged_event {
            AppEvent::QsoLogged { ref callsign, .. } => assert_eq!(callsign, "SP6INA"),
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }
        {
            let Ok(db_now) = fixture.ingestor.db.legacy_writer().try_lock() else {
                panic!("db lock must already be released when event is published");
            };
            assert_eq!(
                db_now.count_all().unwrap(),
                1,
                "record must already be inserted in database when QsoLogged is observed"
            );
        }
        {
            let Ok(awards_now) = fixture.ingestor.awards_sink().engine().try_lock() else {
                panic!("awards lock must not be held when event is observed");
            };
            assert!(
                awards_now.worked_calls.contains("SP6INA", "20m", "CW"),
                "AwardsEngine applied the commit delta before QsoLogged"
            );
        }
        assert_eq!(
            scp_guard.len(),
            0,
            "ScpEngine must not have registered the callsign when QsoLogged is observed"
        );
        drop(scp_guard);

        let Ok(join_res) = handle.join() else {
            panic!("ingest worker thread panicked");
        };
        let outcome = match join_res {
            Ok(outcome) => outcome,
            Err(e) => panic!("ingest failed: {e}"),
        };
        assert!(outcome.qso.id.is_some());

        let scp_final = fixture
            .ingestor
            .scp
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(scp_final.search("SP6INA", 5), vec!["SP6INA".to_string()]);
    }

    #[test]
    fn ingest_outcome_effects_match_policy() {
        const ALL_ORIGINS: [QsoOrigin; 6] = [
            QsoOrigin::Form,
            QsoOrigin::Contest,
            QsoOrigin::WsjtX,
            QsoOrigin::Js8Call,
            QsoOrigin::LanPeer,
            QsoOrigin::RestApi,
        ];

        for origin in ALL_ORIGINS {
            let fixture = TestFixture::new();
            let qso = sample_valid_qso("SP6INA");
            let outcome = match fixture.ingestor.ingest(qso, origin) {
                Ok(outcome) => outcome,
                Err(e) => panic!("ingest failed for origin {origin:?}: {e}"),
            };

            assert_eq!(outcome.origin, origin);
            assert_eq!(outcome.effects, origin.policy().effects);
        }
    }

    #[test]
    fn ingest_normalizes_callsign_to_uppercase() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.callsign = "  sp6ina  ".to_string();

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected successful ingest, got error: {e}"),
        };

        assert_eq!(outcome.qso.callsign, "SP6INA");
        let Some(id) = outcome.qso.id else {
            panic!("expected qso.id to be assigned");
        };
        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.callsign, "SP6INA");

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(
                awards
                    .worked_calls
                    .combinations()
                    .iter()
                    .any(|(c, _, _)| c == "SP6INA")
            );
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.search("SP6INA", 5), vec!["SP6INA".to_string()]);
        }

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged { callsign, .. }) => {
                assert_eq!(callsign, "SP6INA");
            }
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }
    }

    #[test]
    fn ingest_normalizes_mode_to_uppercase() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.mode = "  cw  ".to_string();

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected successful ingest, got error: {e}"),
        };

        assert_eq!(outcome.qso.mode, "CW");
        let Some(id) = outcome.qso.id else {
            panic!("expected qso.id to be assigned");
        };
        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.mode, "CW");

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged { mode, .. }) => {
                assert_eq!(mode, "CW");
            }
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }
    }

    #[test]
    fn ingest_calculates_band_when_empty_and_freq_present() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.band = "   ".to_string();
        qso.freq = Some(14.025);

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected successful ingest, got error: {e}"),
        };

        assert_eq!(outcome.qso.band, "20m");
        let Some(id) = outcome.qso.id else {
            panic!("expected qso.id to be assigned");
        };
        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.band, "20m");

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        match fixture.events_rx.try_recv() {
            Ok(AppEvent::QsoLogged { band, .. }) => {
                assert_eq!(band, "20m");
            }
            other => panic!("expected AppEvent::QsoLogged, got {other:?}"),
        }
    }

    #[test]
    fn ingest_rest_api_missing_date_rejects_with_date_format_issue() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.qso_date = String::new();

        let result = fixture.ingestor.ingest(qso, QsoOrigin::RestApi);
        match result {
            Err(IngestError::Invalid(QsoIssue::DateFormat(ref raw))) => {
                assert_eq!(raw, "");
            }
            other => {
                panic!("expected Err(IngestError::Invalid(QsoIssue::DateFormat)), got {other:?}")
            }
        }

        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }
    }

    #[test]
    fn ingest_rest_api_missing_time_rejects_with_time_format_issue() {
        let mut fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.time_on = String::new();

        let result = fixture.ingestor.ingest(qso, QsoOrigin::RestApi);
        match result {
            Err(IngestError::Invalid(QsoIssue::Time {
                field,
                part,
                ref raw,
            })) => {
                assert_eq!(field, TimeField::On);
                assert_eq!(part, TimePart::Format);
                assert_eq!(raw, "");
            }
            other => {
                panic!("expected Err(IngestError::Invalid(QsoIssue::Time(Format))), got {other:?}")
            }
        }

        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }
    }

    #[test]
    fn ingest_wsjtx_missing_date_stores_with_advisory_issue() {
        let fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.qso_date = String::new();

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::WsjtX) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected advisory ingest for WsjtX to succeed, got error: {e}"),
        };

        assert_eq!(outcome.origin, QsoOrigin::WsjtX);
        assert_eq!(
            outcome.advisory_issue,
            Some(QsoIssue::DateFormat(String::new()))
        );
        let Some(id) = outcome.qso.id else {
            panic!("expected advisory record to have assigned id");
        };
        assert!(id > 0);
        assert_eq!(fixture.count_qsos(), 1);

        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.qso_date, "");

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.search("SP6INA", 5), vec!["SP6INA".to_string()]);
        }
    }

    #[test]
    fn ingest_js8call_missing_time_stores_with_advisory_issue() {
        let fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.time_on = String::new();

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Js8Call) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected advisory ingest for Js8Call to succeed, got error: {e}"),
        };

        assert_eq!(outcome.origin, QsoOrigin::Js8Call);
        assert_eq!(
            outcome.advisory_issue,
            Some(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Format,
                raw: String::new(),
            })
        );
        let Some(id) = outcome.qso.id else {
            panic!("expected advisory record to have assigned id");
        };
        assert!(id > 0);
        assert_eq!(fixture.count_qsos(), 1);

        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.time_on, "");

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.search("SP6INA", 5), vec!["SP6INA".to_string()]);
        }
    }

    #[test]
    fn ingest_updates_scp_engine() {
        let fixture = TestFixture::new();
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0);
        }

        let qso = sample_valid_qso("DL1ABC");
        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected ingest to succeed: {e}"),
        };
        assert!(outcome.qso.id.is_some());

        let scp = fixture
            .ingestor
            .scp
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(scp.search("DL1ABC", 5), vec!["DL1ABC".to_string()]);
    }

    #[test]
    fn ingest_updates_awards_engine() {
        let fixture = TestFixture::new();
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 0);
            assert_eq!(awards.worked_dxcc_all().len(), 0);
        }

        let qso = sample_valid_qso("SP6INA");
        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected ingest to succeed: {e}"),
        };
        assert!(outcome.qso.id.is_some());

        let awards = fixture
            .ingestor
            .awards_sink()
            .engine()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(awards.worked_calls.combinations().contains(&(
            "SP6INA".to_string(),
            "20m".to_string(),
            "CW".to_string()
        )));
        assert!(awards.worked_dxcc_all().contains(&269));
    }

    #[test]
    fn ingest_normalizes_existing_date_and_time_format_without_fabrication() {
        let fixture = TestFixture::new();
        let mut qso = sample_valid_qso("SP6INA");
        qso.qso_date = "2026-10-13".to_string();
        qso.time_on = "14:25:36".to_string();
        qso.time_off = Some("14:30:00".to_string());

        let outcome = match fixture.ingestor.ingest(qso, QsoOrigin::Form) {
            Ok(outcome) => outcome,
            Err(e) => panic!("expected ingest to succeed with formatted date and time: {e}"),
        };

        assert_eq!(outcome.qso.qso_date, "20261013");
        assert_eq!(outcome.qso.time_on, "142536");
        assert_eq!(outcome.qso.time_off, Some("143000".to_string()));

        let Some(id) = outcome.qso.id else {
            panic!("expected qso.id to be assigned");
        };
        let Some(stored) = fixture.get_qso(id) else {
            panic!("expected stored QSO in database");
        };
        assert_eq!(stored.qso_date, "20261013");
        assert_eq!(stored.time_on, "142536");
        assert_eq!(stored.time_off, Some("143000".to_string()));
    }

    #[test]
    fn ingest_skips_duplicate_for_lan_peer_only() {
        let fixture = TestFixture::new();
        let qso = sample_valid_qso("SP6INA");
        let res1 = fixture.ingestor.ingest(qso.clone(), QsoOrigin::LanPeer);
        assert!(res1.is_ok(), "first LAN QSO must be accepted");

        let res2 = fixture.ingestor.ingest(qso, QsoOrigin::LanPeer);
        assert!(
            matches!(res2, Err(IngestError::Duplicate)),
            "second LAN QSO must be rejected as duplicate"
        );
        assert_eq!(fixture.count_qsos(), 1);
    }

    #[test]
    fn ingest_database_uniqueness_rejects_identical_duplicates_for_all_origins() {
        let origins = [
            QsoOrigin::Form,
            QsoOrigin::Contest,
            QsoOrigin::WsjtX,
            QsoOrigin::Js8Call,
            QsoOrigin::RestApi,
        ];
        for origin in origins {
            let fixture = TestFixture::new();
            let qso = sample_valid_qso("SP6INA");
            let res1 = fixture.ingestor.ingest(qso.clone(), origin);
            assert!(res1.is_ok(), "first ingest failed for {origin:?}");
            let res2 = fixture.ingestor.ingest(qso, origin);
            assert!(
                matches!(res2, Err(IngestError::Duplicate)),
                "database-level uniqueness must reject duplicate for {origin:?}"
            );
            assert_eq!(
                fixture.count_qsos(),
                1,
                "expected exactly 1 record in database for {origin:?}"
            );
        }
    }

    #[test]
    fn ingest_allows_distinct_qsos_for_all_origins() {
        let origins = [
            QsoOrigin::Form,
            QsoOrigin::Contest,
            QsoOrigin::WsjtX,
            QsoOrigin::Js8Call,
            QsoOrigin::RestApi,
        ];
        for origin in origins {
            let fixture = TestFixture::new();
            let qso1 = sample_valid_qso("SP6INA");
            let res1 = fixture.ingestor.ingest(qso1, origin);
            assert!(res1.is_ok(), "first ingest failed for {origin:?}");
            let mut qso2 = sample_valid_qso("SP6INA");
            qso2.time_on = "130000".to_string();
            let res2 = fixture.ingestor.ingest(qso2, origin);
            assert!(res2.is_ok(), "distinct QSO must be allowed for {origin:?}");
            assert_eq!(
                fixture.count_qsos(),
                2,
                "expected 2 records in database for {origin:?}"
            );
        }
    }

    #[test]
    fn duplicate_lan_qso_produces_no_post_effects() {
        let mut fixture = TestFixture::new();
        let qso = sample_valid_qso("SP6INA");
        let res1 = fixture.ingestor.ingest(qso.clone(), QsoOrigin::LanPeer);
        assert!(res1.is_ok());

        // Odczytaj zdarzenie pierwszego zapisu
        assert!(fixture.events_rx.try_recv().is_ok());

        // Próba ponownego zapisu duplikatu z sieci LAN
        let res2 = fixture.ingestor.ingest(qso, QsoOrigin::LanPeer);
        assert!(matches!(res2, Err(IngestError::Duplicate)));

        // Upewnij się, że nie wyemitowano żadnego nowego zdarzenia
        assert!(fixture.events_rx.try_recv().is_err());
        assert_eq!(fixture.count_qsos(), 1);
    }

    #[test]
    fn concurrent_identical_ingest_creates_single_qso() {
        let fixture = TestFixture::new();
        let ingestor = fixture.ingestor.clone();

        let mut handles = Vec::new();
        for _ in 0..8 {
            let ing = ingestor.clone();
            handles.push(std::thread::spawn(move || {
                let qso = sample_valid_qso("SP6INA");
                ing.ingest(qso, QsoOrigin::LanPeer)
            }));
        }

        let mut successes = 0;
        let mut duplicates = 0;
        for h in handles {
            match h.join().unwrap() {
                Ok(_) => successes += 1,
                Err(IngestError::Duplicate) => duplicates += 1,
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }

        assert_eq!(successes, 1, "exactly one concurrent ingest should succeed");
        assert_eq!(
            duplicates, 7,
            "remaining concurrent attempts should be rejected as duplicates"
        );
        assert_eq!(
            fixture.count_qsos(),
            1,
            "database should contain exactly 1 QSO"
        );
    }

    /// `3.5` (`A-LOW-02`): rekord zapisany kiedyś z `V` nie zmienia się ani przy ponownym
    /// imporcie tego samego QSO, ani przy edycji innego pola.
    #[test]
    fn a_low_02_a_stored_verified_status_is_left_alone() {
        let fixture = TestFixture::new();
        let mut old = sample_valid_qso("SP6OLD");
        old.lotw_qsl_rcvd = "V".to_string();
        let row = old.clone();
        let id = fixture
            .ingestor
            .db()
            .write_blocking(move |db| db.insert_qso(&row))
            .unwrap();

        let options = crate::core::ingest::ImportOptions {
            origin: crate::core::database::ChangeOrigin::Import,
            journal_id: "DEFAULT".to_string(),
            enrich: true,
            keep_probable_duplicates: false,
        };
        let report = fixture
            .ingestor
            .import_batch(vec![old.clone()], &options)
            .unwrap();
        assert_eq!((report.inserted, report.skipped_duplicates), (0, 1));
        assert_eq!(fixture.qsos_for_journal("DEFAULT")[0].lotw_qsl_rcvd, "V");

        old.comment = Some("edited".to_string());
        fixture
            .ingestor
            .update_existing_scoped(id, "DEFAULT", old)
            .unwrap()
            .unwrap();
        let stored = &fixture.qsos_for_journal("DEFAULT")[0];
        assert_eq!(stored.comment.as_deref(), Some("edited"));
        assert_eq!(stored.lotw_qsl_rcvd, "V");
    }

    #[test]
    fn editing_qso_validates_fields_and_updates_awards_engine() {
        let fixture = TestFixture::new();

        // 1. Zapisz początkowe QSO
        let qso = sample_valid_qso("SP6INA");
        let outcome = fixture
            .ingestor
            .ingest(qso, QsoOrigin::Form)
            .expect("initial ingest must succeed");
        let id = outcome.qso.id.expect("id must be assigned");

        // Sprawdź stan AwardsEngine
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }

        // 2. Edycja z niepoprawnymi polami (puste pasmo bez częstotliwości) -> odrzucenie
        let mut invalid_qso = outcome.qso.clone();
        invalid_qso.band = String::new();
        invalid_qso.freq = None;
        let err = fixture.ingestor.update_existing(id, invalid_qso);
        assert!(matches!(
            err,
            Err(IngestError::Invalid(QsoIssue::EmptyBand))
        ));

        // 3. Edycja ze zmianą pasma i emisji (np. 40m SSB)
        let mut edited_qso = outcome.qso.clone();
        edited_qso.band = "40m".to_string();
        edited_qso.mode = "SSB".to_string();
        edited_qso.freq = Some(7.150);

        let res = fixture
            .ingestor
            .update_existing(id, edited_qso)
            .expect("update_existing must succeed");
        let updated = res.expect("record must exist");
        assert_eq!(updated.band, "40m");
        assert_eq!(updated.mode, "SSB");

        // 4. Silnik AwardsEngine musi odzwierciedlać nowy stan (brak 20m CW, obecność 40m SSB)
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(
                !awards.worked_calls.combinations().contains(&(
                    "SP6INA".to_string(),
                    "20m".to_string(),
                    "CW".to_string()
                )),
                "stary stan 20m CW nie może pozostać po edycji"
            );
            assert!(
                awards.worked_calls.combinations().contains(&(
                    "SP6INA".to_string(),
                    "40m".to_string(),
                    "SSB".to_string()
                )),
                "nowy stan 40m SSB musi być zarejestrowany w AwardsEngine"
            );
        }

        // 5. Aktualizacja nieistniejącego ID zwraca Ok(None)
        let ghost_qso = sample_valid_qso("K1ABC");
        let ghost_res = fixture
            .ingestor
            .update_existing(999_999, ghost_qso)
            .expect("query should succeed");
        assert_eq!(ghost_res, None);
    }

    #[test]
    fn single_qso_ingest_rolls_back_and_emits_no_event_on_storage_failure() {
        let mut fixture = TestFixture::new();

        {
            let db = fixture
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            db.raw_conn()
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_single_insert BEFORE INSERT ON qso_records
                 WHEN NEW.callsign = 'FAILME'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected single insert failure');
                 END;",
                )
                .unwrap();
        }

        let qso = sample_valid_qso("FAILME");
        let res = fixture.ingestor.ingest(qso, QsoOrigin::Form);

        assert!(
            matches!(res, Err(IngestError::Storage(_))),
            "must return Storage error on DB failure"
        );
        assert_eq!(
            fixture.count_qsos(),
            0,
            "baza danych musi pozostac pusta po nieudanym zapisie"
        );

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(
                awards.worked_calls.len(),
                0,
                "AwardsEngine nie moze zarejestrowac nieudanego QSO"
            );
        }
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(
                scp.len(),
                0,
                "ScpEngine nie moze zarejestrowac nieudanego QSO"
            );
        }
        assert!(
            matches!(fixture.events_rx.try_recv(), Err(TryRecvError::Empty)),
            "AppEvent::QsoLogged nie moze zostac wyemitowany przed commitem"
        );
    }

    #[test]
    fn qso_update_rolls_back_and_preserves_state_on_storage_failure() {
        let fixture = TestFixture::new();

        // 1. Zapisz poprawne QSO
        let qso = sample_valid_qso("SP6INA");
        let outcome = fixture
            .ingestor
            .ingest(qso, QsoOrigin::Form)
            .expect("initial ingest must succeed");
        let id = outcome.qso.id.expect("id must be present");
        assert_eq!(fixture.count_qsos(), 1);

        // 2. Dodaj trigger uniemozliwiajacy aktualizacje znaku na 'FAILUPDATE'
        {
            let db = fixture
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            db.raw_conn()
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_update BEFORE UPDATE ON qso_records
                 WHEN NEW.callsign = 'FAILUPDATE'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected update failure');
                 END;",
                )
                .unwrap();
        }

        // 3. Proba aktualizacji zwraca blad
        let mut bad_update = sample_valid_qso("FAILUPDATE");
        bad_update.band = "40m".to_string();
        let res = fixture.ingestor.update_existing(id, bad_update);
        assert!(matches!(res, Err(IngestError::Storage(_))));

        // 4. Oryginalny stan w bazie danych jest nienaruszony
        let current = fixture.get_qso(id).expect("qso must still exist");
        assert_eq!(current.callsign, "SP6INA");
        assert_eq!(current.band, "20m");

        // 5. AwardsEngine nadal odzwierciedla oryginalny stan
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
            assert!(!awards.worked_calls.combinations().contains(&(
                "FAILUPDATE".to_string(),
                "40m".to_string(),
                "CW".to_string()
            )));
        }
    }

    #[test]
    fn awards_rebuild_uses_committed_database_state() {
        let fixture = TestFixture::new();

        let qso1 = sample_valid_qso("SP1AAA");
        let mut qso2 = sample_valid_qso("SP2BBB");
        qso2.time_on = "120500".to_string();

        fixture.ingestor.ingest(qso1, QsoOrigin::Form).unwrap();
        fixture.ingestor.ingest(qso2, QsoOrigin::Form).unwrap();
        assert_eq!(fixture.count_qsos(), 2);

        // Celowo czyścimy stan AwardsEngine
        {
            let mut awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *awards = AwardsEngine::new();
            assert_eq!(awards.worked_calls.len(), 0);
        }

        // Odbudowujemy stan z bazy danych
        fixture.ingestor.rebuild_derived_state("DEFAULT").unwrap();

        // AwardsEngine został w 100% zrekonstruowany z SQLite
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 2);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP1AAA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
            assert!(awards.worked_calls.combinations().contains(&(
                "SP2BBB".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
        }
    }

    #[test]
    fn scp_rebuild_from_database_restores_consistency() {
        let fixture = TestFixture::new();

        let qso1 = sample_valid_qso("SP1AAA");
        let mut qso2 = sample_valid_qso("SP2BBB");
        qso2.time_on = "120500".to_string();

        fixture.ingestor.ingest(qso1, QsoOrigin::Form).unwrap();
        fixture.ingestor.ingest(qso2, QsoOrigin::Form).unwrap();

        // Celowo zanieczyszczamy ScpEngine fałszywym znakiem
        {
            let mut scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            scp.insert("BOGUSCALL99");
            assert_eq!(scp.len(), 3);
        }

        // Odbudowujemy stan z bazy
        fixture.ingestor.rebuild_derived_state("DEFAULT").unwrap();

        // ScpEngine zawiera tylko znaki z bazy SQLite
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 2);
            assert_eq!(scp.search("BOGUSCALL99", 5).len(), 0);
            assert_eq!(scp.search("SP1", 5).len(), 1);
            assert_eq!(scp.search("SP2", 5).len(), 1);
        }
    }

    #[test]
    fn v141_rebuild_derived_state_is_scoped_to_one_journal() {
        let fixture = TestFixture::new();
        fixture.create_journal("CONTEST");
        fixture
            .ingestor
            .ingest(sample_valid_qso("SP1AAA"), QsoOrigin::Form)
            .unwrap();
        let mut contest = sample_valid_qso("SP9ZZZ");
        contest.journal_id = Some("CONTEST".to_string());
        fixture.ingestor.ingest(contest, QsoOrigin::Form).unwrap();

        fixture.ingestor.rebuild_derived_state("DEFAULT").unwrap();

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.scoped_journal_id.as_deref(), Some("DEFAULT"));
            assert_eq!(awards.worked_calls.len(), 1);
            assert!(
                awards
                    .worked_calls
                    .combinations()
                    .iter()
                    .all(|(call, _, _)| call == "SP1AAA")
            );
        }
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 1);
            assert_eq!(scp.search("SP1", 5), ["SP1AAA"]);
            assert_eq!(scp.search("SP9", 5), [] as [String; 0]);
        }

        fixture.ingestor.rebuild_derived_state("CONTEST").unwrap();
        let awards = fixture
            .ingestor
            .awards_sink()
            .engine()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(awards.scoped_journal_id.as_deref(), Some("CONTEST"));
        assert!(
            awards
                .worked_calls
                .combinations()
                .iter()
                .all(|(call, _, _)| call == "SP9ZZZ")
        );
    }

    #[test]
    fn v141_deferred_update_stores_without_reading_the_journal_for_awards() {
        let mut fixture = TestFixture::new();
        let outcome = fixture
            .ingestor
            .ingest(sample_valid_qso("SP1AAA"), QsoOrigin::Form)
            .unwrap();
        let id = outcome.qso.id.unwrap();
        while fixture.events_rx.try_recv().is_ok() {}

        let mut edited = outcome.qso.clone();
        edited.callsign = "sp3xyz".to_string();
        let edit = |id| {
            fixture.ingestor.edit_records(
                "DEFAULT",
                vec![RecordChange {
                    id,
                    changes: diff(&outcome.qso, &edited),
                }],
                OnConflict::Ask,
                ChangeOrigin::Edit,
            )
        };
        let ChangeOutcome::Done(done) = edit(id).unwrap() else {
            panic!("the edited row exists");
        };
        let updated = done.changes[0].after().unwrap().clone();

        // Zapis, normalizacja i SCP działają jak w pełnej ścieżce; zdarzenie publikuje
        // wywołujący po przebudowie dyplomów (audyt MED-08).
        assert_eq!(updated.callsign, "SP3XYZ");
        assert_eq!(fixture.get_qso(id).unwrap().callsign, "SP3XYZ");
        assert_eq!(
            fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .search("SP3", 5),
            ["SP3XYZ"]
        );
        assert!(
            fixture.events_rx.try_recv().is_err(),
            "no event before the caller rebuilt the awards"
        );
        fixture.ingestor.publish_qso_updated(&updated);
        match fixture.events_rx.try_recv().expect("event must be emitted") {
            AppEvent::QsoLogged { callsign, .. } => assert_eq!(callsign, "SP3XYZ"),
            other => panic!("expected QsoLogged, got {other:?}"),
        }

        // `v1.5.0` #6: dyplomy zmieniła delta `Updated` przy `COMMIT` (bez odczytu dziennika
        // i bez przebudowy) — stary znak zniknął, nowy jest, zanim wywołujący opublikuje event.
        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let combinations = awards.worked_calls.combinations();
            assert!(!combinations.iter().any(|(call, _, _)| call == "SP1AAA"));
            assert!(combinations.iter().any(|(call, _, _)| call == "SP3XYZ"));
        }

        // Brak wiersza to odmowa, bez zapisu i bez zdarzenia.
        assert!(matches!(
            edit(999_999).unwrap(),
            ChangeOutcome::Refused(Refusal::Missing)
        ));
        assert!(fixture.events_rx.try_recv().is_err());

        // Pełna ścieżka (REST API) nadal przebudowuje dyplomy z bazy.
        fixture
            .ingestor
            .update_existing_scoped(id, "DEFAULT", updated)
            .unwrap()
            .unwrap();
        let awards = fixture
            .ingestor
            .awards_sink()
            .engine()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            awards
                .worked_calls
                .combinations()
                .iter()
                .any(|(call, _, _)| call == "SP3XYZ")
        );
        assert!(
            !awards
                .worked_calls
                .combinations()
                .iter()
                .any(|(call, _, _)| call == "SP1AAA")
        );
    }

    #[test]
    fn qso_logged_event_is_emitted_only_after_commit() {
        let mut fixture = TestFixture::new();

        let qso = sample_valid_qso("SP5CCC");
        let outcome = fixture.ingestor.ingest(qso, QsoOrigin::Form).unwrap();
        let id = outcome.qso.id.expect("id must be assigned after commit");

        // Po wyjściu z ingest zdarzenie zostało opublikowane
        let event = fixture.events_rx.try_recv().expect("event must be emitted");
        match event {
            AppEvent::QsoLogged { ref callsign, .. } => assert_eq!(callsign, "SP5CCC"),
            other => panic!("expected QsoLogged, got {other:?}"),
        }

        // W bazie danych rekord już istnieje i jest odczytywalny
        let stored = fixture
            .get_qso(id)
            .expect("qso must be present in database");
        assert_eq!(stored.callsign, "SP5CCC");
    }

    #[test]
    fn event_delivery_failure_does_not_lose_committed_qso() {
        let TestFixture {
            ingestor,
            events_rx,
        } = TestFixture::new();

        // Zwalniamy odbiornik zdarzen (symulacja braku aktywnych subskrybentow)
        drop(events_rx);

        let qso = sample_valid_qso("SP9DDD");
        let outcome = ingestor
            .ingest(qso, QsoOrigin::Form)
            .expect("ingest must succeed even if no listeners exist");
        let id = outcome.qso.id.expect("id must be assigned");

        // Rekord w bazie danych zostal bezpiecznie i trwale zapisany
        let db = ingestor
            .db
            .legacy_writer()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(db.count_all().unwrap(), 1);
        let stored = db
            .get_qso_by_id(id)
            .unwrap()
            .expect("committed qso must remain in SQLite");
        assert_eq!(stored.callsign, "SP9DDD");
    }
}
