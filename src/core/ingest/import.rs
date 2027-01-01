// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zbiorczy import rekordów QSO w potoku `core::ingest` (PIPE-3).

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;

use crate::core::database::ChangeOrigin;
use crate::core::database::LogDatabase;
use crate::core::entry_command::is_not_a_callsign;
use crate::core::qso::{QsoIdentity, QsoIssue, QsoRecord};

use super::enrich::{
    apply_prefix_info, canonical_band, normalize_new_confirmations, normalize_qso_fields,
};
use super::{IngestError, QsoIngestor};

/// Opcje sterujące zbiorczym importem rekordów QSO (`QsoIngestor::import_batch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    /// Skąd przychodzi partia (`qso_history.origin`).
    pub origin: ChangeOrigin,
    pub journal_id: String,
    pub enrich: bool,
    /// Store records that only look like an existing QSO (see [`PROBABLE_DUPLICATE_WINDOW_SECS`])
    /// instead of skipping them.
    pub keep_probable_duplicates: bool,
}

/// Raport z wykonania zbiorczego importu rekordów QSO (`QsoIngestor::import_batch`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportReport {
    pub inserted: usize,
    pub rejected_invalid: usize,
    pub skipped_duplicates: usize,
    /// Records skipped (or, with `keep_probable_duplicates`, stored) because a QSO with the same
    /// call, band and mode exists within the tolerance window.
    pub probable_duplicates: usize,
    /// Ile zapisanych QSO nie ma własnego znaku. Program go nie dopisuje, bo nie wie, jaką stacją
    /// je zrobiono.
    pub without_own_call: usize,
    /// Ile zapisanych QSO nie ma raportu nadanego albo odebranego; program go nie wymyśla.
    pub without_report: usize,
    pub first_issue: Option<QsoIssue>,
}

/// Tyle QSO zapisuje jedno zadanie pisarza w [`QsoIngestor::import_in_chunks`]; mniej niż
/// `BATCH_DELTA_LIMIT`, więc widok i dyplomy dostają zmiany bez przebudowy całego dziennika.
pub const IMPORT_CHUNK: usize = 1000;

/// Jak skończył się import porcjami.
#[derive(Debug)]
pub enum ImportEnd {
    Done,
    Cancelled,
    Failed(IngestError),
}

/// Wynik [`QsoIngestor::import_in_chunks`].
#[derive(Debug)]
pub struct ChunkedImport {
    pub report: ImportReport,
    /// Ile QSO miało zostać zapisanych (bez duplikatów i odrzuconych).
    pub total: usize,
    pub end: ImportEnd,
}

/// Same call, band and mode closer than this are treated as the same contact, which is what
/// differs between WSJT-X (seconds), loggers that round to the minute and service downloads.
pub const PROBABLE_DUPLICATE_WINDOW_SECS: i64 = 120;
/// Largest frequency difference of a probable duplicate when both records carry a frequency.
pub const PROBABLE_DUPLICATE_FREQ_HZ: u64 = 1_000;

/// Existing contacts by (call, band, mode) for the tolerant duplicate check.
#[derive(Default)]
struct ProbableDuplicateIndex {
    by_key: HashMap<(String, String, String), Vec<(i64, Option<u64>)>>,
}

impl ProbableDuplicateIndex {
    fn key(identity: &QsoIdentity) -> (String, String, String) {
        (
            identity.callsign.clone(),
            identity.band.clone(),
            identity.mode.clone(),
        )
    }

    fn instant(identity: &QsoIdentity) -> Option<i64> {
        crate::core::qso::utc_epoch_seconds(&identity.date, &identity.time)
    }

    fn insert(&mut self, identity: &QsoIdentity) {
        if let Some(at) = Self::instant(identity) {
            self.by_key
                .entry(Self::key(identity))
                .or_default()
                .push((at, identity.freq_hz));
        }
    }

    fn matches(&self, identity: &QsoIdentity) -> bool {
        let Some(at) = Self::instant(identity) else {
            return false;
        };
        self.by_key.get(&Self::key(identity)).is_some_and(|known| {
            known.iter().any(|(other_at, other_freq)| {
                let close_in_time = (at - other_at).abs() <= PROBABLE_DUPLICATE_WINDOW_SECS;
                let close_in_freq = match (identity.freq_hz, other_freq) {
                    (Some(a), Some(b)) => a.abs_diff(*b) <= PROBABLE_DUPLICATE_FREQ_HZ,
                    _ => true,
                };
                close_in_time && close_in_freq
            })
        })
    }
}

impl QsoIngestor {
    /// Przetwarza i zapisuje zbiorczo partię rekordów QSO (np. z importu ADIF).
    ///
    /// Kolejność kroków:
    /// 1. Pobranie istniejących tożsamości `QsoIdentity` dla `options.journal_id` z puli
    ///    czytelników `DbHandle` (`v1.5.0` #3).
    /// 2. Dla każdego rekordu w kolejności wejściowej (bez trzymania blokad):
    ///    - przypisanie `qso.journal_id = Some(options.journal_id.clone())`,
    ///    - normalizacja pól przez `normalize_qso_fields` (dedukcja pasma z częstotliwości,
    ///      normalizacja wielkości liter i formatów dat/czasu),
    ///    - opcjonalne wzbogacenie brakujących pól z `PrefixMatcher` (gdy `options.enrich == true`
    ///      oraz `qso.dxcc.is_none()`),
    ///    - walidacja `qso.validate()` w trybie `Reject` (zliczenie `rejected_invalid` i zapamiętanie
    ///      pierwszego `QsoIssue`),
    ///    - deduplikacja przez `qso.identity()` względem rekordów w bazie i zaakceptowanych
    ///      wcześniej w tej samej partii (`skipped_duplicates`).
    /// 3. Zapis zaakceptowanych rekordów przez `LogDatabase::batch_insert_new_qsos` w jednym
    ///    zadaniu pisarza `DbHandle` (pomijany dla pustej partii); tożsamość zapisana równolegle
    ///    po kroku 1 to pominięty duplikat, a nie błąd całej partii (`A-MED-05`).
    /// 4. Rejestracja zapisanych rekordów w `AwardsEngine` pod osobną blokadą.
    /// 5. Dodanie znaków wywoławczych zapisanych rekordów do `ScpEngine` pod osobną blokadą.
    pub fn import_batch(
        &self,
        qsos: Vec<QsoRecord>,
        options: &ImportOptions,
    ) -> Result<ImportReport, IngestError> {
        let journal = options.journal_id.clone();
        let (seen, mut late) = self
            .db
            .read_blocking(move |db| known_qsos(db, &journal))
            .map_err(IngestError::Storage)?;
        late.keep = options.keep_probable_duplicates;
        let (accepted, counts) = self.prepare_import(seen, qsos, options, &|| false);
        if accepted.is_empty() {
            return Ok(counts.report(0));
        }
        let origin = options.origin;
        let stored = self
            .db
            .write_blocking(move |db| store_new(db, accepted, origin, late))
            .map_err(IngestError::Storage)?;
        Ok(self.finish_import(&stored, counts))
    }

    /// Jak [`Self::import_batch`], ale zapis idzie porcjami po [`IMPORT_CHUNK`], każda w osobnym
    /// zadaniu pisarza (`F-MED-24`): zapis z formularza wchodzi między porcje, a delty zostają
    /// rekordowe. `on_stored` po każdej porcji dostaje `(zapisane, wszystkie do zapisu)` — pierwszy
    /// raz przed zapisem, z zerem — i zwraca `false`, gdy operator przerwał. Raport zawsze podaje
    /// dokładną liczbę zapisanych QSO, także po błędzie.
    pub fn import_in_chunks(
        &self,
        qsos: Vec<QsoRecord>,
        options: &ImportOptions,
        on_stored: &mut dyn FnMut(usize, usize) -> bool,
    ) -> ChunkedImport {
        self.import_until(qsos, options, &|| false, on_stored)
    }

    /// Jak [`Self::import_in_chunks`]; `cancelled` przerywa też przygotowanie QSO, zanim jest co
    /// zapisać.
    pub fn import_until(
        &self,
        qsos: Vec<QsoRecord>,
        options: &ImportOptions,
        cancelled: &dyn Fn() -> bool,
        on_stored: &mut dyn FnMut(usize, usize) -> bool,
    ) -> ChunkedImport {
        let journal = options.journal_id.clone();
        let seen = self.db.read_blocking(move |db| known_qsos(db, &journal));
        let (seen, mut late) = match seen {
            Ok(seen) => seen,
            Err(e) => {
                return ChunkedImport {
                    report: ImportCounts::default().report(0),
                    total: 0,
                    end: ImportEnd::Failed(IngestError::Storage(e)),
                };
            }
        };
        late.keep = options.keep_probable_duplicates;
        let (mut accepted, mut counts) = self.prepare_import(seen, qsos, options, cancelled);
        if cancelled() {
            return ChunkedImport {
                report: counts.report(0),
                total: accepted.len(),
                end: ImportEnd::Cancelled,
            };
        }
        let total = accepted.len();
        let origin = options.origin;
        let mut inserted = 0;
        let mut end = ImportEnd::Done;
        while !accepted.is_empty() {
            if !on_stored(inserted, total) {
                end = ImportEnd::Cancelled;
                break;
            }
            let rest = accepted.split_off(accepted.len().min(IMPORT_CHUNK));
            let chunk = std::mem::replace(&mut accepted, rest);
            match self
                .db
                .write_blocking(move |db| store_new(db, chunk, origin, late))
            {
                Ok(done) => {
                    inserted += done.stored.len();
                    counts.add(&done);
                    self.learn_calls(&done.stored);
                    late = done.late;
                }
                Err(e) => {
                    end = ImportEnd::Failed(IngestError::Storage(e));
                    break;
                }
            }
        }
        if matches!(end, ImportEnd::Done) && total > 0 {
            on_stored(inserted, total);
        }
        ChunkedImport {
            report: counts.report(inserted),
            total,
            end,
        }
    }

    /// Jak [`Self::import_batch`], dla kodu `async` (synchronizacja LAN): odczyt tożsamości i
    /// zapis partii czekają na wątki bazy (`DbHandle::read`/`write`) bez blokowania workera
    /// Tokio. Wynik i kolejność kroków są identyczne.
    pub async fn import_batch_async(
        &self,
        qsos: Vec<QsoRecord>,
        options: &ImportOptions,
    ) -> Result<ImportReport, IngestError> {
        let journal = options.journal_id.clone();
        let (seen, mut late) = self
            .db
            .read(move |db| known_qsos(db, &journal))
            .await
            .map_err(IngestError::Storage)?;
        late.keep = options.keep_probable_duplicates;
        let (accepted, counts) = self.prepare_import(seen, qsos, options, &|| false);
        if accepted.is_empty() {
            return Ok(counts.report(0));
        }
        let origin = options.origin;
        let stored = self
            .db
            .write(move |db| store_new(db, accepted, origin, late))
            .await
            .map_err(IngestError::Storage)?;
        Ok(self.finish_import(&stored, counts))
    }

    /// Krok 2: normalizacja, wzbogacenie, walidacja i deduplikacja partii (bez bazy).
    fn prepare_import(
        &self,
        mut seen_identities: HashSet<QsoIdentity>,
        qsos: Vec<QsoRecord>,
        options: &ImportOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> (Vec<QsoRecord>, ImportCounts) {
        let mut probable = ProbableDuplicateIndex::default();
        for identity in &seen_identities {
            probable.insert(identity);
        }

        let mut accepted = Vec::with_capacity(qsos.len());
        let mut counts = ImportCounts::default();

        // QSO z innej stacji albo z programu cyfrowego nie ginie przez dziwny znak.
        let checks_calls = matches!(options.origin, ChangeOrigin::Import | ChangeOrigin::Api);
        for (index, mut qso) in qsos.into_iter().enumerate() {
            if index % 256 == 0 && cancelled() {
                break;
            }
            qso.journal_id = Some(options.journal_id.clone());

            normalize_qso_fields(&mut qso);
            canonical_band(&mut qso);
            normalize_new_confirmations(&mut qso);

            if options.enrich
                && qso.dxcc.is_none()
                && let Some(info) = self.prefixes.lookup(&qso.callsign)
            {
                apply_prefix_info(&mut qso, &info);
            }

            let checked = if checks_calls && is_not_a_callsign(&qso.callsign) {
                Err(QsoIssue::CallsignChars(qso.callsign.clone()))
            } else {
                qso.validate()
            };
            if let Err(issue) = checked {
                counts.rejected_invalid += 1;
                if counts.first_issue.is_none() {
                    counts.first_issue = Some(issue);
                }
                continue;
            }

            let identity = qso.identity();
            if identity.is_complete() {
                if seen_identities.contains(&identity) {
                    counts.skipped_duplicates += 1;
                    continue;
                }
                if probable.matches(&identity) {
                    counts.probable_duplicates += 1;
                    if !options.keep_probable_duplicates {
                        continue;
                    }
                }
                probable.insert(&identity);
                seen_identities.insert(identity);
            }

            accepted.push(qso);
        }
        (accepted, counts)
    }

    /// Kroki 4–5: dyplomy i SCP dla zapisanych rekordów, każdy pod osobną blokadą.
    fn finish_import(&self, done: &StoredPart, mut counts: ImportCounts) -> ImportReport {
        counts.add(done);
        // Dyplomy zmieniła już delta importu przy `COMMIT` (`AwardsSink`, `v1.5.0` #6); duża
        // partia (`JournalReset`) przebudowuje je odbiorca UI.
        self.learn_calls(&done.stored);

        counts.report(done.stored.len())
    }

    fn learn_calls(&self, stored: &[QsoRecord]) {
        let mut scp = self.scp.lock().unwrap_or_else(PoisonError::into_inner);
        for qso in stored {
            if !is_not_a_callsign(&qso.callsign) {
                scp.insert(&qso.callsign);
            }
        }
    }
}

fn without_own_call(stored: &[QsoRecord]) -> usize {
    let lacks = crate::core::own_station::lacks_own_call;
    stored.iter().filter(|qso| lacks(qso)).count()
}

/// QSO zapisane równolegle (formularz, WSJT-X, REST, LAN) po odczycie tożsamości dziennika.
#[derive(Default)]
struct LateQsos {
    journal: String,
    /// Wiersze o wyższym numerze jeszcze nie były porównane z importem.
    after: i64,
    index: ProbableDuplicateIndex,
    /// Prawdopodobne duplikaty zostają (`keep_probable_duplicates`).
    keep: bool,
}

/// Tożsamości dziennika i miejsce, od którego trzeba patrzeć na nowe QSO. Numer jest czytany
/// pierwszy: QSO zapisane pomiędzy najwyżej zostanie porównane dwa razy.
fn known_qsos(
    db: &LogDatabase,
    journal: &str,
) -> rusqlite::Result<(HashSet<QsoIdentity>, LateQsos)> {
    let late = LateQsos {
        journal: journal.to_string(),
        after: db.last_qso_id()?,
        ..LateQsos::default()
    };
    Ok((db.existing_identities(journal)?, late))
}

/// Wynik zapisu jednej partii.
struct StoredPart {
    stored: Vec<QsoRecord>,
    raced: usize,
    probable: usize,
    late: LateQsos,
}

#[cfg(test)]
thread_local! {
    /// Test: co robi inny program między odczytem a zapisem partii.
    static BETWEEN_CHECK_AND_WRITE: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

/// Krok 3 w zadaniu pisarza (`10B.1a`, `A-MED-05`): zapis partii z pominięciem tożsamości i
/// prawdopodobnych duplikatów, które pojawiły się w bazie po odczycie z puli.
fn store_new(
    db: &mut LogDatabase,
    mut accepted: Vec<QsoRecord>,
    origin: ChangeOrigin,
    mut late: LateQsos,
) -> rusqlite::Result<StoredPart> {
    // Blokada zapisu od odczytu do zapisu: między nimi nic nie dopisze także inny program.
    let tx = db.write_tx()?;
    let mut exact = HashSet::new();
    for identity in db.identities_after(&late.journal, late.after)? {
        late.index.insert(&identity);
        exact.insert(identity);
    }
    #[cfg(test)]
    if let Some(other) = BETWEEN_CHECK_AND_WRITE.take() {
        other();
    }
    let mut probable = 0;
    if !late.index.by_key.is_empty() {
        accepted.retain(|qso| {
            let identity = qso.identity();
            let twin = identity.is_complete()
                && !exact.contains(&identity)
                && late.index.matches(&identity);
            probable += usize::from(twin);
            !twin || late.keep
        });
    }
    let kept = db.with_origin(origin, |db| db.batch_insert_new_qsos(&accepted))?;
    late.after = db.last_qso_id()?;
    tx.commit()?;
    let raced = kept.iter().filter(|k| !**k).count();
    let stored = accepted
        .into_iter()
        .zip(kept)
        .filter_map(|(qso, kept)| kept.then_some(qso))
        .collect();
    Ok(StoredPart {
        stored,
        raced,
        probable,
        late,
    })
}

fn without_report(stored: &[QsoRecord]) -> usize {
    let lacks = |report: &str| report.trim().is_empty();
    let either = |qso: &&QsoRecord| lacks(&qso.rst_sent) || lacks(&qso.rst_rcvd);
    stored.iter().filter(either).count()
}

/// Liczniki partii (wszystko poza liczbą zapisanych rekordów).
#[derive(Default)]
struct ImportCounts {
    rejected_invalid: usize,
    skipped_duplicates: usize,
    probable_duplicates: usize,
    without_own_call: usize,
    without_report: usize,
    first_issue: Option<QsoIssue>,
}

impl ImportCounts {
    /// `A-MED-05`: razem z duplikatami zapisanymi równolegle po odczycie tożsamości.
    fn add(&mut self, done: &StoredPart) {
        self.skipped_duplicates += done.raced;
        self.probable_duplicates += done.probable;
        self.without_own_call += without_own_call(&done.stored);
        self.without_report += without_report(&done.stored);
    }

    fn report(self, inserted: usize) -> ImportReport {
        ImportReport {
            inserted,
            rejected_invalid: self.rejected_invalid,
            skipped_duplicates: self.skipped_duplicates,
            probable_duplicates: self.probable_duplicates,
            without_own_call: self.without_own_call,
            without_report: self.without_report,
            first_issue: self.first_issue,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use tokio::sync::broadcast::error::TryRecvError;

    use super::super::tests::{TestFixture, sample_valid_qso};
    use super::{ImportOptions, ImportReport};
    use crate::core::ingest::IngestError;
    use crate::core::qso::{QsoIssue, QsoRecord};

    fn default_options(enrich: bool) -> ImportOptions {
        ImportOptions {
            origin: crate::core::database::ChangeOrigin::Import,
            journal_id: "DEFAULT".to_string(),
            enrich,
            keep_probable_duplicates: false,
        }
    }

    #[test]
    fn import_skips_duplicates_across_hhmm_and_hhmmss() {
        let fixture = TestFixture::new();

        let mut qso_hhmm = sample_valid_qso("SP6INA");
        qso_hhmm.time_on = "12:34:56".to_string();

        let mut qso_hhmmss = sample_valid_qso("SP6INA");
        qso_hhmmss.time_on = "123456".to_string();

        let input_len = 2;
        let report = match fixture
            .ingestor
            .import_batch(vec![qso_hhmm, qso_hhmmss], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            report,
            ImportReport {
                inserted: 1,
                rejected_invalid: 0,
                skipped_duplicates: 1,
                probable_duplicates: 0,
                without_own_call: 1,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(
            report.inserted + report.rejected_invalid + report.skipped_duplicates,
            input_len
        );
        assert_eq!(fixture.count_qsos(), 1);

        let stored = fixture.qsos_for_journal("DEFAULT");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].callsign, "SP6INA");
        assert_eq!(stored[0].time_on, "123456");

        // Wariant duplikatu względem rekordu już znajdującego się w bazie (123456 vs 12:34:56).
        let mut qso_db_dup = sample_valid_qso("SP6INA");
        qso_db_dup.time_on = "123456".to_string();

        let second_report = match fixture
            .ingestor
            .import_batch(vec![qso_db_dup], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected second import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            second_report,
            ImportReport {
                inserted: 0,
                rejected_invalid: 0,
                skipped_duplicates: 1,
                probable_duplicates: 0,
                without_own_call: 0,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(fixture.count_qsos(), 1);

        // Rekord z inną sekundą (12:34:57) ma inną tożsamość, ale jest prawdopodobnym
        // duplikatem (STAGE-V140-S4): domyślnie pominięty i zgłoszony, a na żądanie zapisany.
        let mut qso_diff_sec = sample_valid_qso("SP6INA");
        qso_diff_sec.time_on = "123457".to_string();

        let third_report = match fixture
            .ingestor
            .import_batch(vec![qso_diff_sec.clone()], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected third import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            third_report,
            ImportReport {
                inserted: 0,
                rejected_invalid: 0,
                skipped_duplicates: 0,
                probable_duplicates: 1,
                without_own_call: 0,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(fixture.count_qsos(), 1);

        let mut keep = default_options(false);
        keep.keep_probable_duplicates = true;
        let fourth_report = match fixture.ingestor.import_batch(vec![qso_diff_sec], &keep) {
            Ok(report) => report,
            Err(e) => panic!("expected fourth import_batch to succeed, got error: {e}"),
        };
        assert_eq!(
            fourth_report,
            ImportReport {
                inserted: 1,
                rejected_invalid: 0,
                skipped_duplicates: 0,
                probable_duplicates: 1,
                without_own_call: 1,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(fixture.count_qsos(), 2);
    }

    #[test]
    fn import_counts_invalid_and_keeps_first_issue() {
        let fixture = TestFixture::new();

        let qso_valid = sample_valid_qso("SP6INA");

        let mut qso_invalid_first = sample_valid_qso("K1ABC");
        qso_invalid_first.band = String::new();
        qso_invalid_first.freq = None;

        let mut qso_invalid_second = sample_valid_qso("DL1XYZ");
        qso_invalid_second.cqz = Some(99);

        let batch = vec![qso_valid, qso_invalid_first, qso_invalid_second];
        let input_len = batch.len();

        let report = match fixture
            .ingestor
            .import_batch(batch, &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(report.inserted, 1);
        assert_eq!(report.rejected_invalid, 2);
        assert_eq!(report.skipped_duplicates, 0);
        assert_eq!(report.first_issue, Some(QsoIssue::EmptyBand));
        assert_eq!(
            report.inserted + report.rejected_invalid + report.skipped_duplicates,
            input_len
        );

        assert_eq!(fixture.count_qsos(), 1);
        let stored = fixture.qsos_for_journal("DEFAULT");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].callsign, "SP6INA");
    }

    #[test]
    fn import_assigns_journal() {
        let fixture = TestFixture::new();
        fixture.create_journal("CONTEST_2026");

        let mut qso_none_journal = sample_valid_qso("SP6INA");
        qso_none_journal.journal_id = None;
        qso_none_journal.time_on = "120000".to_string();

        let mut qso_other_journal = sample_valid_qso("K1ABC");
        qso_other_journal.journal_id = Some("INNY".to_string());
        qso_other_journal.time_on = "120500".to_string();

        let options = ImportOptions {
            origin: crate::core::database::ChangeOrigin::Import,
            journal_id: "CONTEST_2026".to_string(),
            enrich: false,
            keep_probable_duplicates: false,
        };

        let report = match fixture
            .ingestor
            .import_batch(vec![qso_none_journal, qso_other_journal], &options)
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            report,
            ImportReport {
                inserted: 2,
                rejected_invalid: 0,
                skipped_duplicates: 0,
                probable_duplicates: 0,
                without_own_call: 2,
                first_issue: None,
                without_report: 0,
            }
        );

        assert_eq!(fixture.qsos_for_journal("DEFAULT").len(), 0);
        let stored = fixture.qsos_for_journal("CONTEST_2026");
        assert_eq!(stored.len(), 2);
        for qso in &stored {
            assert_eq!(qso.journal_id.as_deref(), Some("CONTEST_2026"));
        }
    }

    #[test]
    fn import_enrich_option() {
        // Przypadek 1: enrich = false -> brak lookupu i brak modyfikacji pól wzbogacanych.
        let fixture_no_enrich = TestFixture::new();
        let mut qso_unmodified = sample_valid_qso("SP6INA");
        qso_unmodified.dxcc = None;
        qso_unmodified.country = None;
        qso_unmodified.continent = None;
        qso_unmodified.cqz = None;
        qso_unmodified.ituz = None;

        let report_no_enrich = match fixture_no_enrich
            .ingestor
            .import_batch(vec![qso_unmodified], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch(enrich=false) to succeed, got error: {e}"),
        };
        assert_eq!(report_no_enrich.inserted, 1);

        let stored_no_enrich = fixture_no_enrich.qsos_for_journal("DEFAULT");
        assert_eq!(stored_no_enrich.len(), 1);
        assert_eq!(stored_no_enrich[0].dxcc, None);
        assert_eq!(stored_no_enrich[0].country, None);
        assert_eq!(stored_no_enrich[0].continent, None);
        assert_eq!(stored_no_enrich[0].cqz, None);
        assert_eq!(stored_no_enrich[0].ituz, None);

        // Przypadek 2: enrich = true -> uzupełniane tylko brakujące poprawne pola, istniejące zachowane.
        let fixture_enrich = TestFixture::new();

        // 2a. Wszystkie pola DXCC brakujące -> pełne wzbogacenie z PrefixMatcher.
        let mut qso_missing = sample_valid_qso("SP6INA");
        qso_missing.time_on = "120000".to_string();

        // 2b. Brak dxcc, ale część pól ustawiona -> uzupełnienie tylko brakujących, bez nadpisywania.
        let mut qso_partial = sample_valid_qso("K1ABC");
        qso_partial.time_on = "120100".to_string();
        qso_partial.dxcc = None;
        qso_partial.country = Some("Custom USA".to_string());
        qso_partial.continent = Some("   ".to_string());
        qso_partial.cqz = Some(4);
        qso_partial.ituz = None;

        // 2c. Istniejące dxcc -> brak nadpisania jakichkolwiek pól.
        let mut qso_preset = sample_valid_qso("SP6INA");
        qso_preset.band = "40m".to_string();
        qso_preset.time_on = "120200".to_string();
        qso_preset.dxcc = Some(230);
        qso_preset.country = Some("Germany".to_string());
        qso_preset.continent = Some("AF".to_string());
        qso_preset.cqz = Some(14);
        qso_preset.ituz = Some(27);

        // 2d. Rekord zwracający zerowe/puste wartości z PrefixMatcher -> brak zapisu 0/pustych.
        let mut qso_zero = sample_valid_qso("ZERO1AA");
        qso_zero.time_on = "120300".to_string();

        let report_enrich = match fixture_enrich.ingestor.import_batch(
            vec![qso_missing, qso_partial, qso_preset, qso_zero],
            &default_options(true),
        ) {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch(enrich=true) to succeed, got error: {e}"),
        };
        assert_eq!(report_enrich.inserted, 4);

        let stored = fixture_enrich.qsos_for_journal("DEFAULT");
        assert_eq!(stored.len(), 4);

        let find_by_time = |time_on: &str| -> &QsoRecord {
            match stored.iter().find(|q| q.time_on == time_on) {
                Some(q) => q,
                None => panic!("expected stored QSO with time_on={time_on}"),
            }
        };

        let s_missing = find_by_time("120000");
        assert_eq!(s_missing.dxcc, Some(269));
        assert_eq!(s_missing.country.as_deref(), Some("Poland"));
        assert_eq!(s_missing.continent.as_deref(), Some("EU"));
        assert_eq!(s_missing.cqz, Some(15));
        assert_eq!(s_missing.ituz, Some(28));

        let s_partial = find_by_time("120100");
        assert_eq!(s_partial.dxcc, Some(291));
        assert_eq!(s_partial.country.as_deref(), Some("Custom USA"));
        assert_eq!(s_partial.continent.as_deref(), Some("NA"));
        assert_eq!(s_partial.cqz, Some(4));
        assert_eq!(s_partial.ituz, Some(8));

        let s_preset = find_by_time("120200");
        assert_eq!(s_preset.dxcc, Some(230));
        assert_eq!(s_preset.country.as_deref(), Some("Germany"));
        assert_eq!(s_preset.continent.as_deref(), Some("AF"));
        assert_eq!(s_preset.cqz, Some(14));
        assert_eq!(s_preset.ituz, Some(27));

        let s_zero = find_by_time("120300");
        assert_eq!(s_zero.dxcc, None);
        assert_eq!(s_zero.country, None);
        assert_eq!(s_zero.continent, None);
        assert_eq!(s_zero.cqz, None);
        assert_eq!(s_zero.ituz, None);
    }

    #[test]
    fn import_registers_awards_and_scp() {
        let mut fixture = TestFixture::new();

        let mut qso_valid_1 = sample_valid_qso("SP6INA");
        qso_valid_1.time_on = "120000".to_string();

        let mut qso_valid_2 = QsoRecord::new("K1ABC", "40m", "SSB");
        qso_valid_2.qso_date = "20261013".to_string();
        qso_valid_2.time_on = "120500".to_string();
        qso_valid_2.freq = Some(7.150);

        let mut qso_duplicate = sample_valid_qso("SP6INA");
        qso_duplicate.time_on = "120000".to_string();

        let mut qso_invalid = sample_valid_qso("DL1XYZ");
        qso_invalid.band = String::new();
        qso_invalid.freq = None;
        qso_invalid.time_on = "121000".to_string();

        let batch = vec![qso_valid_1, qso_valid_2, qso_duplicate, qso_invalid];
        let input_len = batch.len();

        let report = match fixture.ingestor.import_batch(batch, &default_options(true)) {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            report,
            ImportReport {
                inserted: 2,
                rejected_invalid: 1,
                skipped_duplicates: 1,
                probable_duplicates: 0,
                without_own_call: 2,
                first_issue: Some(QsoIssue::EmptyBand),
                without_report: 0,
            }
        );
        assert_eq!(
            report.inserted + report.rejected_invalid + report.skipped_duplicates,
            input_len
        );
        assert_eq!(fixture.count_qsos(), 2);

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 2);
            assert!(awards.worked_calls.combinations().contains(&(
                "SP6INA".to_string(),
                "20m".to_string(),
                "CW".to_string()
            )));
            assert!(awards.worked_calls.combinations().contains(&(
                "K1ABC".to_string(),
                "40m".to_string(),
                "SSB".to_string()
            )));
            assert!(awards.worked_dxcc_all().contains(&269));
            assert!(awards.worked_dxcc_all().contains(&291));
            assert_eq!(
                awards.wpx.get("SP6").map(|m| m.counters.worked),
                Some(1),
                "duplicate record must not be registered a second time in AwardsEngine"
            );
        }

        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 2);
            assert_eq!(scp.search("SP6INA", 5), vec!["SP6INA".to_string()]);
            assert_eq!(scp.search("K1ABC", 5), vec!["K1ABC".to_string()]);
            assert_eq!(scp.search("DL1XYZ", 5), Vec::<String>::new());
        }

        assert!(
            matches!(fixture.events_rx.try_recv(), Err(TryRecvError::Empty)),
            "import_batch must not publish per-record events on EventBus"
        );
    }

    #[test]
    fn import_empty_batch_returns_zero_report() {
        let mut fixture = TestFixture::new();

        let report = match fixture
            .ingestor
            .import_batch(Vec::new(), &default_options(true))
        {
            Ok(report) => report,
            Err(e) => panic!("expected empty import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            report,
            ImportReport {
                inserted: 0,
                rejected_invalid: 0,
                skipped_duplicates: 0,
                probable_duplicates: 0,
                without_own_call: 0,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(fixture.count_qsos(), 0);
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));
    }

    #[test]
    fn import_storage_error_does_not_update_awards_or_scp() {
        let mut fixture = TestFixture::new();
        let qso_1 = sample_valid_qso("SP6INA");
        let mut qso_2 = sample_valid_qso("K1ABC");
        qso_2.time_on = "124000".to_string();

        let invalid_journal_options = ImportOptions {
            origin: crate::core::database::ChangeOrigin::Import,
            journal_id: "NIE_ISTNIEJE".to_string(),
            enrich: true,
            keep_probable_duplicates: false,
        };

        let result = fixture
            .ingestor
            .import_batch(vec![qso_1, qso_2], &invalid_journal_options);
        assert!(
            matches!(result, Err(IngestError::Storage(_))),
            "expected Err(IngestError::Storage(_)) on FK violation, got {result:?}"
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
    fn import_report_accounts_for_every_input_record() {
        let fixture = TestFixture::new();

        let mut qso_empty_call = sample_valid_qso("   ");
        qso_empty_call.time_on = "110000".to_string();

        let mut qso_ok_1 = sample_valid_qso("SP6INA");
        qso_ok_1.time_on = "110500".to_string();

        let mut qso_dup_1 = sample_valid_qso("sp6ina");
        qso_dup_1.time_on = "110500".to_string();

        let mut qso_bad_band = sample_valid_qso("K1ABC");
        qso_bad_band.band = String::new();
        qso_bad_band.freq = None;

        let mut qso_ok_2 = sample_valid_qso("K1ABC");
        qso_ok_2.time_on = "111000".to_string();

        let batch = vec![qso_empty_call, qso_ok_1, qso_dup_1, qso_bad_band, qso_ok_2];
        let input_len = batch.len();

        let report = match fixture
            .ingestor
            .import_batch(batch, &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(report.inserted, 2);
        assert_eq!(report.rejected_invalid, 2);
        assert_eq!(report.skipped_duplicates, 1);
        assert_eq!(report.first_issue, Some(QsoIssue::EmptyCallsign));
        assert_eq!(
            report.inserted + report.rejected_invalid + report.skipped_duplicates,
            input_len
        );
    }

    #[test]
    fn import_skips_duplicate_already_in_database() {
        let fixture = TestFixture::new();

        let mut qso_existing = sample_valid_qso("SP6INA");
        qso_existing.time_on = "123400".to_string();

        let first_report = match fixture
            .ingestor
            .import_batch(vec![qso_existing], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected initial import_batch to succeed, got error: {e}"),
        };
        assert_eq!(first_report.inserted, 1);
        assert_eq!(fixture.count_qsos(), 1);

        let mut qso_dup_in_db = sample_valid_qso("SP6INA");
        qso_dup_in_db.time_on = "123400".to_string();

        let mut qso_new = sample_valid_qso("K1ABC");
        qso_new.time_on = "130000".to_string();

        let second_report = match fixture
            .ingestor
            .import_batch(vec![qso_dup_in_db, qso_new], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected second import_batch to succeed, got error: {e}"),
        };

        assert_eq!(
            second_report,
            ImportReport {
                inserted: 1,
                rejected_invalid: 0,
                skipped_duplicates: 1,
                probable_duplicates: 0,
                without_own_call: 1,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(fixture.count_qsos(), 2);
    }

    #[test]
    fn import_batch_infers_band_from_freq_and_normalizes_date_time() {
        let fixture = TestFixture::new();

        let mut qso = sample_valid_qso("sp6ina");
        qso.band = String::new();
        qso.freq = Some(14.074);
        qso.qso_date = "2026-10-18".to_string();
        qso.time_on = "12:34:56".to_string();
        qso.time_off = Some("12:35:10".to_string());

        let report = match fixture
            .ingestor
            .import_batch(vec![qso], &default_options(false))
        {
            Ok(report) => report,
            Err(e) => panic!("expected import_batch to succeed, got error: {e}"),
        };

        assert_eq!(report.inserted, 1);
        assert_eq!(report.rejected_invalid, 0);
        assert_eq!(report.skipped_duplicates, 0);

        let stored = fixture.qsos_for_journal("DEFAULT");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].callsign, "SP6INA");
        assert_eq!(stored[0].band, "20m");
        assert_eq!(stored[0].qso_date, "20261018");
        assert_eq!(stored[0].time_on, "123456");
        assert_eq!(stored[0].time_off, Some("123510".to_string()));
    }

    #[test]
    fn import_batch_failure_in_middle_record_rolls_back_all_rows_and_side_effects() {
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
                    "CREATE TEMP TRIGGER fail_middle_qso BEFORE INSERT ON qso_records
                 WHEN NEW.callsign = 'FAILME'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected failpoint in middle record');
                 END;",
                )
                .unwrap();
        }

        let mut qso1 = sample_valid_qso("SP1AAA");
        qso1.time_on = "120000".to_string();

        let mut qso2 = sample_valid_qso("FAILME");
        qso2.time_on = "120100".to_string();

        let mut qso3 = sample_valid_qso("SP3CCC");
        qso3.time_on = "120200".to_string();

        let res = fixture
            .ingestor
            .import_batch(vec![qso1, qso2, qso3], &default_options(false));

        assert!(
            matches!(res, Err(IngestError::Storage(_))),
            "import_batch must return Storage error, got: {res:?}"
        );
        assert_eq!(
            fixture.count_qsos(),
            0,
            "wszystkie rekordy musza zostac wycofane (ROLLBACK) po bledzie w srodku batcha"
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
                "brak skutkow ubocznych w AwardsEngine"
            );
        }
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 0, "brak skutkow ubocznych w ScpEngine");
        }
        assert!(
            matches!(fixture.events_rx.try_recv(), Err(TryRecvError::Empty)),
            "brak emisji AppEvent po rollbacku"
        );
    }

    #[test]
    fn import_batch_failure_in_last_record_rolls_back_all_rows_and_side_effects() {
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
                    "CREATE TEMP TRIGGER fail_last_qso BEFORE INSERT ON qso_records
                 WHEN NEW.callsign = 'FAILME'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected failpoint in last record');
                 END;",
                )
                .unwrap();
        }

        let mut qso1 = sample_valid_qso("SP1AAA");
        qso1.time_on = "120000".to_string();

        let mut qso2 = sample_valid_qso("SP2BBB");
        qso2.time_on = "120100".to_string();

        let mut qso3 = sample_valid_qso("FAILME");
        qso3.time_on = "120200".to_string();

        let res = fixture
            .ingestor
            .import_batch(vec![qso1, qso2, qso3], &default_options(false));

        assert!(matches!(res, Err(IngestError::Storage(_))));
        assert_eq!(
            fixture.count_qsos(),
            0,
            "wszystkie wczesniejsze rekordy musza zostac wycofane, gdy ostatni zawiedzie"
        );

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
        assert!(matches!(
            fixture.events_rx.try_recv(),
            Err(TryRecvError::Empty)
        ));
    }

    #[test]
    fn import_batch_atomic_rollback_allows_clean_idempotent_retry() {
        let fixture = TestFixture::new();

        {
            let db = fixture
                .ingestor
                .db
                .legacy_writer()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            db.raw_conn()
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_once BEFORE INSERT ON qso_records
                 WHEN NEW.callsign = 'FAILME'
                 BEGIN
                     SELECT RAISE(ABORT, 'temporary failure');
                 END;",
                )
                .unwrap();
        }

        let mut qso1 = sample_valid_qso("SP1AAA");
        qso1.time_on = "120000".to_string();

        let mut qso2 = sample_valid_qso("FAILME");
        qso2.time_on = "120100".to_string();

        // 1. Pierwsza proba zawodzi
        let res1 = fixture
            .ingestor
            .import_batch(vec![qso1.clone(), qso2], &default_options(false));
        assert!(res1.is_err());
        assert_eq!(fixture.count_qsos(), 0);

        // 2. Usuniecie trefnego rekordu i ponowienie batcha
        let mut qso3 = sample_valid_qso("SP2BBB");
        qso3.time_on = "120200".to_string();

        let res2 = fixture
            .ingestor
            .import_batch(vec![qso1, qso3], &default_options(false))
            .expect("retry without bad record must succeed");

        assert_eq!(res2.inserted, 2);
        assert_eq!(fixture.count_qsos(), 2);

        {
            let awards = fixture
                .ingestor
                .awards_sink()
                .engine()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(awards.worked_calls.len(), 2);
        }
        {
            let scp = fixture
                .ingestor
                .scp
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(scp.len(), 2);
        }
    }

    /// `10B.1a` (`A-MED-05`): QSO o tej samej tożsamości zapisane równolegle w oknie między
    /// odczytem tożsamości z puli a zapisem partii jest pominiętym duplikatem w raporcie —
    /// pozostałe rekordy partii są zapisane, a import nie kończy się `IngestError::Storage`.
    #[test]
    fn a_med_05_identity_written_after_the_identity_read_is_a_skipped_duplicate() {
        use crate::core::awards::AwardsEngine;
        use crate::core::database::{DbHandle, LogDatabase};
        use crate::core::events::EventBus;
        use crate::core::ingest::QsoIngestor;
        use crate::core::prefix::PrefixMatcher;
        use crate::core::scp::ScpEngine;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let handle = DbHandle::new(Arc::new(Mutex::new(
            LogDatabase::open(dir.path().join("log.db")).unwrap(),
        )));
        let ingestor = QsoIngestor::new(
            handle.clone(),
            Arc::new(Mutex::new(AwardsEngine::new())),
            Arc::new(Mutex::new(ScpEngine::new())),
            Arc::new(PrefixMatcher::empty()),
            EventBus::new(16),
        );
        let mut racer = sample_valid_qso("SP6INA");
        racer.journal_id = Some("DEFAULT".to_string());
        racer.time_on = "120000".to_string();
        let duplicate = racer.clone();
        let mut fresh = sample_valid_qso("SP1AAA");
        fresh.time_on = "120000".to_string();

        // Zapis równoległy czeka na pisarzu, aż import (po odczycie tożsamości z puli)
        // ustawi swoją partię w kolejce, i dopiero wtedy zapisuje tę samą tożsamość.
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (outer, inner) = (handle.clone(), handle.clone());
        let racing_writer = std::thread::spawn(move || {
            outer.write_blocking(move |db| {
                started_tx.send(()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(10);
                while inner.queued_writes() == 0 && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                db.insert_qso(&racer).map(|_| ())
            })
        });
        started_rx.recv().unwrap();
        let report = ingestor
            .import_batch(vec![fresh, duplicate], &default_options(false))
            .expect("the import survives a racing duplicate");
        racing_writer.join().unwrap().unwrap();

        assert_eq!(
            report,
            ImportReport {
                inserted: 1,
                rejected_invalid: 0,
                skipped_duplicates: 1,
                probable_duplicates: 0,
                without_own_call: 1,
                first_issue: None,
                without_report: 0,
            }
        );
        assert_eq!(handle.read_blocking(LogDatabase::count_all).unwrap(), 2);
    }

    #[test]
    fn batch_insert_qsos_rolls_back_all_records_on_unique_constraint_violation() {
        let fixture = TestFixture::new();
        let db = fixture
            .ingestor
            .db
            .legacy_writer()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        // Istniejacy rekord w bazie
        let mut existing = sample_valid_qso("SP6INA");
        existing.journal_id = Some("DEFAULT".to_string());
        existing.time_on = "120000".to_string();
        db.insert_qso(&existing).unwrap();
        assert_eq!(db.count_all().unwrap(), 1);

        // Batch z dwoma nowymi rekordami i jednym naruszajacym UNIQUE
        let mut qso1 = sample_valid_qso("SP1AAA");
        qso1.journal_id = Some("DEFAULT".to_string());
        qso1.time_on = "120000".to_string();

        let mut qso2 = sample_valid_qso("SP2BBB");
        qso2.journal_id = Some("DEFAULT".to_string());
        qso2.time_on = "120000".to_string();

        let mut dup = sample_valid_qso("SP6INA");
        dup.journal_id = Some("DEFAULT".to_string());
        dup.time_on = "120000".to_string();

        let res = db.batch_insert_qsos(&[qso1, qso2, dup]);
        assert!(
            matches!(res, Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation)
        );

        // Po wycofaniu: tylko 1 oryginalny rekord, zaden z batcha nie zostal zapisany
        assert_eq!(db.count_all().unwrap(), 1);
        let qsos = db.get_all_qsos().unwrap();
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].callsign, "SP6INA");
    }
}

#[cfg(test)]
mod probable_duplicate_tests {
    use super::super::tests::{TestFixture, sample_valid_qso};
    use super::ImportOptions;

    fn options(keep: bool) -> ImportOptions {
        ImportOptions {
            origin: crate::core::database::ChangeOrigin::Import,
            journal_id: "DEFAULT".to_string(),
            enrich: false,
            keep_probable_duplicates: keep,
        }
    }

    fn stored(fixture: &TestFixture) -> usize {
        fixture
            .ingestor
            .db()
            .legacy_writer()
            .lock()
            .unwrap()
            .count_all()
            .unwrap()
    }

    #[test]
    fn minute_precision_and_rounded_frequency_are_a_probable_duplicate() {
        let fixture = TestFixture::new();
        let mut original = sample_valid_qso("SP6INA");
        original.time_on = "123415".to_string();
        original.freq = Some(14.074_123);
        let first = fixture
            .ingestor
            .import_batch(vec![original], &options(false))
            .unwrap();
        assert_eq!(first.inserted, 1);

        let mut rounded = sample_valid_qso("SP6INA");
        rounded.time_on = "1234".to_string();
        rounded.freq = Some(14.074);
        let report = fixture
            .ingestor
            .import_batch(vec![rounded.clone()], &options(false))
            .unwrap();
        assert_eq!((report.inserted, report.probable_duplicates), (0, 1));
        assert_eq!(stored(&fixture), 1);

        let kept = fixture
            .ingestor
            .import_batch(vec![rounded], &options(true))
            .unwrap();
        assert_eq!((kept.inserted, kept.probable_duplicates), (1, 1));
        assert_eq!(stored(&fixture), 2);
    }

    #[test]
    fn distinct_contacts_are_not_probable_duplicates() {
        let fixture = TestFixture::new();
        let mut base = sample_valid_qso("SP6INA");
        base.time_on = "120000".to_string();
        fixture
            .ingestor
            .import_batch(vec![base.clone()], &options(false))
            .unwrap();

        let mut later = base.clone();
        later.time_on = "120300".to_string();
        let mut other_band = base.clone();
        other_band.band = "40m".to_string();
        other_band.freq = Some(7.025);
        let mut other_mode = base.clone();
        other_mode.mode = "SSB".to_string();
        other_mode.rst_sent = "59".to_string();
        other_mode.rst_rcvd = "59".to_string();
        let mut far_frequency = base.clone();
        far_frequency.time_on = "120030".to_string();
        far_frequency.freq = Some(14.035);
        let mut other_call = base;
        other_call.callsign = "DL1ABC".to_string();

        let report = fixture
            .ingestor
            .import_batch(
                vec![later, other_band, other_mode, far_frequency, other_call],
                &options(false),
            )
            .unwrap();
        assert_eq!(report.inserted, 5, "{report:?}");
        assert_eq!(report.probable_duplicates, 0);
    }

    #[test]
    fn probable_duplicates_inside_one_batch_are_detected() {
        let fixture = TestFixture::new();
        let mut first = sample_valid_qso("JA1XYZ");
        first.time_on = "080010".to_string();
        let mut second = first.clone();
        second.time_on = "0801".to_string();
        let report = fixture
            .ingestor
            .import_batch(vec![first, second], &options(false))
            .unwrap();
        assert_eq!((report.inserted, report.probable_duplicates), (1, 1));
    }

    /// `D-04-MED-10`: inny program nie dopisze tego samego QSO między sprawdzeniem a zapisem.
    #[test]
    fn v160_7c_nobody_writes_between_the_check_and_the_import() {
        use crate::core::database::{ChangeOrigin, LogDatabase};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.db");
        let mut db = LogDatabase::open(&path).unwrap();
        let (_, late) = super::known_qsos(&db, "DEFAULT").unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        let (sent, tried) = std::sync::mpsc::channel();
        super::BETWEEN_CHECK_AND_WRITE.set(Some(Box::new(move || {
            sent.send(other.execute_batch("BEGIN IMMEDIATE; ROLLBACK"))
                .unwrap();
        })));
        let accepted = vec![sample_valid_qso("SP6INA")];
        let part = super::store_new(&mut db, accepted, ChangeOrigin::Import, late).unwrap();
        assert_eq!(part.stored.len(), 1);
        let refused = tried.recv().unwrap().unwrap_err();
        assert_eq!(
            refused.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
    }
}
