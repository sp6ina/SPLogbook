// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Orkiestracja uploadu oparta na planie (F-20).
//!
//! Ten moduł jest jedynym miejscem, w którym GUI uruchamia wysyłkę do serwisu
//! online. Zakres wyboru pochodzi wyłącznie z
//! [`crate::cloud::upload_plan::UploadPlan`] — jawnego, zmaterializowanego
//! zbioru tożsamości QSO w jednym dzienniku. Transport jest wstrzykiwany do
//! [`run_plan`], więc:
//!
//!  * żaden przycisk nie wybiera już „ostatnich N rekordów”,
//!  * brak aktywnego dziennika jest kontrolowaną odmową,
//!  * paczka jest wysyłana tylko raz i tylko w całości,
//!  * status QSO jest zapisywany dopiero po dowodzie akceptacji paczki,
//!  * częściowy sukces, timeout i anulowanie nigdy nie są raportowane jako sukces.

use crate::cloud::lotw::{TqslSpawnError, run_tqsl_async, tqsl_batch_outcome};
use crate::cloud::upload_checkpoint::{
    BatchState, OutcomeSnapshot, PlanState, RecoveryAction, compute_payload_digest, recovery_action,
};
use crate::cloud::upload_plan::{
    BatchOutcome, JournalId, PlanError, SelectionPolicy, UploadPlan, UploadRunReport, UploadTarget,
    run_plan,
};
use crate::core::database::upload_checkpoint::BatchCheckpointSet;
use crate::core::database::upload_checkpoint::CheckpointError;
use crate::core::database::upload_checkpoint::InterruptedUploadPlan;
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::i18n::{Language, Msg, key};
use crate::gui::app::SpLogApp;
use crate::gui::state::online_sync::{SyncEffect, UploadRun};
#[cfg(test)]
use std::sync::{Arc, Mutex};

type LogTx = std::sync::mpsc::Sender<(String, bool)>;
type EffectTx = std::sync::mpsc::Sender<SyncEffect>;

/// Zadanie pisarza `DbHandle` z wątku blokującego (`10B.1b`, `B-03`): zapisy checkpointów i
/// statusu wysyłki podlegają `SwapGuard` (podmiana pliku bazy czeka na nie albo je odrzuca),
/// a worker Tokio nie czeka na bazę.
async fn db_write<T, F>(db: &DbHandle, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&LogDatabase) -> Result<T, String> + Send + 'static,
{
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        db.write_blocking(move |db| Ok(f(db)))
            .map_err(|error| error.to_string())
            .and_then(|result| result)
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()))
}

/// Odczyt z puli czytelników `DbHandle` z wątku blokującego (`B-03`).
async fn db_read<T, F>(db: &DbHandle, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&LogDatabase) -> Result<T, String> + Send + 'static,
{
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        db.read_blocking(move |db| Ok(f(db)))
            .map_err(|error| error.to_string())
            .and_then(|result| result)
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()))
}

/// Dane uwierzytelniające i konfiguracja potrzebne do wysłania paczki.
///
/// `Debug` redaguje wszystkie sekrety — struktura nigdy nie może wyciec do logu.
#[derive(Clone)]
pub(crate) struct UploadCredentialsSnapshot {
    pub station_callsign: String,
    pub lotw_tqsl_path: String,
    pub lotw_station_location: String,
    pub eqsl_username: String,
    pub eqsl_password: String,
    pub clublog_callsign: String,
    pub clublog_email: String,
    pub clublog_password: String,
    pub clublog_api_key: String,
    pub qrz_api_key: String,
    pub hamqth_username: String,
    pub hamqth_password: String,
    pub cloudlog_url: String,
    pub cloudlog_api_key: String,
    pub cloudlog_station_id: String,
    pub hrdlog_username: String,
    pub hrdlog_upload_code: String,
}

impl std::fmt::Debug for UploadCredentialsSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadCredentialsSnapshot")
            .field("station_callsign", &self.station_callsign)
            .field("lotw_tqsl_path", &self.lotw_tqsl_path)
            .field("lotw_station_location", &self.lotw_station_location)
            .field("eqsl_username", &self.eqsl_username)
            .field("eqsl_password", &"<redacted>")
            .field("clublog_callsign", &self.clublog_callsign)
            .field("clublog_email", &self.clublog_email)
            .field("clublog_password", &"<redacted>")
            .field("clublog_api_key", &"<redacted>")
            .field("qrz_api_key", &"<redacted>")
            .field("hamqth_username", &self.hamqth_username)
            .field("hamqth_password", &"<redacted>")
            .field("cloudlog_url", &self.cloudlog_url)
            .field("cloudlog_api_key", &"<redacted>")
            .field("cloudlog_station_id", &self.cloudlog_station_id)
            .field("hrdlog_username", &self.hrdlog_username)
            .field("hrdlog_upload_code", &"<redacted>")
            .finish()
    }
}

impl UploadCredentialsSnapshot {
    /// Tworzy migawkę konfiguracji. Wartości są kopiowane przed uruchomieniem
    /// zadania, więc późniejsza edycja ustawień nie zmienia trwającej wysyłki.
    pub(crate) fn from_app(app: &SpLogApp) -> Self {
        Self {
            station_callsign: app.config.station.callsign.clone(),
            lotw_tqsl_path: app.config.lotw_tqsl_path.clone(),
            lotw_station_location: app.config.lotw_station_name.clone(),
            eqsl_username: app.config.eqsl_username.clone(),
            eqsl_password: app.config.eqsl_password.clone(),
            clublog_callsign: app.config.clublog_callsign.clone(),
            clublog_email: app.config.clublog_email.clone(),
            clublog_password: app.config.clublog_password.clone(),
            clublog_api_key: app.config.clublog_api_key.clone(),
            qrz_api_key: app.config.qrz_api_key.clone(),
            hamqth_username: app.config.hamqth_username.clone(),
            hamqth_password: app.config.hamqth_password.clone(),
            cloudlog_url: app.config.cloudlog_url.clone(),
            cloudlog_api_key: app.config.cloudlog_api_key.clone(),
            cloudlog_station_id: app.config.cloudlog_station_id.clone(),
            hrdlog_username: app.config.hrdlog_username.clone(),
            hrdlog_upload_code: app.config.hrdlog_upload_code.clone(),
        }
    }
}

/// Sposób dostarczenia jednej paczki do usługi.
#[derive(Clone, Debug)]
pub(crate) enum Transport {
    /// TQSL: podpisanie i wysyłka jednego pliku ADIF na paczkę.
    Tqsl,
    /// eQSL `ImportADIF`: jeden POST na paczkę.
    Eqsl,
    /// Usługa przyjmująca cały ADIF w jednym żądaniu (Club Log, QRZ.com).
    AdifRequest,
    /// Usługa wysyłająca pojedyncze QSO (HamQTH, Cloudlog, HRDLog).
    PerQso,
    /// Testy: zapisuje numer paczki i zgłasza jej przyjęcie, bez sieci. Cała ścieżka
    /// checkpointu (przygotowanie, wynik, lokalny commit) działa jak w produkcji.
    #[cfg(test)]
    Recording(Arc<Mutex<Vec<usize>>>),
}

/// Sposób wysyłki usługi — ten sam, którego używają przyciski Online Sync.
pub(crate) fn transport_for(target: UploadTarget) -> Transport {
    match target {
        UploadTarget::Lotw => Transport::Tqsl,
        UploadTarget::Eqsl => Transport::Eqsl,
        UploadTarget::ClubLog | UploadTarget::Qrz => Transport::AdifRequest,
        UploadTarget::HamQth | UploadTarget::Cloudlog | UploadTarget::HrdLog => Transport::PerQso,
    }
}

/// Błąd rozpoczęcia uploadu (przed wykonaniem jakiegokolwiek żądania).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UploadStartError {
    /// Brak użytecznego identyfikatora dziennika lub inny błąd planu.
    Plan(PlanError),
    /// Baza danych jest niedostępna.
    Database,
    /// Trwałego checkpointu nie udało się utworzyć lub zweryfikować.
    Checkpoint(CheckpointError),
}

/// Buduje plan uploadu dla aktywnego dziennika.
///
/// Plan jest materializowany **przed** uruchomieniem zadania asynchronicznego,
/// więc późniejsza zmiana aktywnego dziennika nie może zmienić jego składu.
pub(crate) fn build_plan(
    app: &SpLogApp,
    target: UploadTarget,
    policy: SelectionPolicy,
) -> Result<UploadPlan, UploadStartError> {
    let journal_id = JournalId::new(&app.active_journal.id).map_err(UploadStartError::Plan)?;
    // `v1.5.0` #6 (O13): kandydaci z puli RO `DbHandle` (bez blokady pisarza w wątku UI).
    let records = {
        let journal = journal_id.clone();
        app.services
            .db
            .read_blocking(move |db| Ok(db.select_upload_candidates_for_journal(&journal, target)))
            .map_err(|_| UploadStartError::Database)?
            .map_err(|_| UploadStartError::Database)?
    };

    UploadPlan::build(
        target,
        journal_id,
        policy,
        uuid::Uuid::new_v4().to_string(),
        crate::cloud::scheduler::now_unix(),
        records,
        target.batch_size(),
    )
    .map_err(UploadStartError::Plan)
}

fn push_log(app: &mut SpLogApp, text: String) {
    app.online.online_sync_logs.push(text);
}

fn start_error_message(lang: Language, target: UploadTarget, error: &UploadStartError) -> String {
    match error {
        UploadStartError::Plan(PlanError::MissingJournal | PlanError::InvalidJournalId) => {
            Msg::new(key::SYNC_UPLOAD_NO_JOURNAL)
                .arg("service", target.label())
                .text(lang)
        }
        UploadStartError::Plan(other) => Msg::new(key::SYNC_UPLOAD_PLAN_ERROR)
            .arg("service", target.label())
            .arg("err", other.to_string())
            .text(lang),
        UploadStartError::Database => Msg::new(key::SYNC_UPLOAD_DB_ERROR)
            .arg("service", target.label())
            .text(lang),
        UploadStartError::Checkpoint(error) => Msg::new(key::SYNC_UPLOAD_CHECKPOINT_REJECTED)
            .arg("service", target.label())
            .arg("err", error)
            .text(lang),
    }
}

/// Znacznik czasu dla trwałych przejść stanu.
///
/// Wydzielony, aby cała ścieżka checkpointów miała jedno źródło czasu i aby
/// testy mogły wstrzykiwać własny zegar do warstwy bazy danych.
fn checkpoint_now() -> u64 {
    crate::cloud::scheduler::now_unix()
}

/// Otwiera albo tworzy trwały checkpoint planu.
///
/// Wywoływane **przed** uruchomieniem zadania asynchronicznego, żeby plan był
/// trwały nawet wtedy, gdy proces zginie natychmiast po kliknięciu.
fn open_checkpoint(
    app: &SpLogApp,
    plan: &UploadPlan,
) -> Result<BatchCheckpointSet, UploadStartError> {
    let plan = plan.clone();
    app.services
        .db
        .write_blocking(move |db| Ok(db.open_or_create_upload_checkpoint(&plan)))
        .map_err(|_| UploadStartError::Database)?
        .map_err(UploadStartError::Checkpoint)
}

/// Błąd uchwytu bazy jako błąd checkpointu (komunikat dla operatora).
fn handle_error(error: &crate::core::database::DbError) -> CheckpointError {
    CheckpointError::Database(error.to_string())
}

/// Uruchamia wysyłkę zmaterializowanego planu.
pub(crate) fn run_upload(
    app: &mut SpLogApp,
    plan: UploadPlan,
    transport: Transport,
    credentials: UploadCredentialsSnapshot,
    lang: Language,
) {
    let target = plan.target();
    let journal_id = plan.journal_id().clone();
    let plan_id = plan.plan_id().to_string();
    let total = plan.total_records();
    let batches = plan.batch_count();

    if total == 0 {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_NOTHING_TO_SEND)
                .arg("service", target.label())
                .arg("journal", journal_id.as_str())
                .text(lang),
        );
        return;
    }

    // F-04: najwyżej jedna wysyłka na usługę. Przycisk jest wtedy zablokowany, a to chroni
    // też przed dwoma kliknięciami w jednej klatce.
    let Some(run) = app.online.uploads.begin(target, batches) else {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_ALREADY_RUNNING)
                .arg("service", target.label())
                .text(lang),
        );
        return;
    };

    // Trwały checkpoint powstaje przed jakimkolwiek transportem.
    let checkpoint = match open_checkpoint(app, &plan) {
        Ok(checkpoint) => checkpoint,
        Err(error) => {
            let message = start_error_message(lang, target, &error);
            push_log(app, message);
            return;
        }
    };
    if checkpoint.plan.state == PlanState::Cancelled {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_PLAN_CANCELLED)
                .arg("service", target.label())
                .arg("plan", &plan_id)
                .text(lang),
        );
        return;
    }

    push_log(
        app,
        Msg::new(key::SYNC_UPLOAD_PLAN_SUMMARY)
            .arg("service", target.label())
            .arg("plan", &plan_id)
            .arg("count", total)
            .arg("batches", batches)
            .arg("journal", journal_id.as_str())
            .text(lang),
    );
    app.gui.chrome.status_message = Some(
        Msg::new(key::SYNC_UPLOAD_PLAN_SUMMARY)
            .arg("service", target.label())
            .arg("plan", &plan_id)
            .arg("count", total)
            .arg("batches", batches)
            .arg("journal", journal_id.as_str())
            .text(lang),
    );

    let resumable = checkpoint.resumable_ordinals();
    let manual = checkpoint.manual_reconciliation_ordinals();
    if resumable.len() < checkpoint.batches.len() {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_RESUMING)
                .arg("service", target.label())
                .arg("plan", &plan_id)
                .arg("resumable", resumable.len())
                .arg("total", checkpoint.batches.len())
                .arg("manual", manual.len())
                .text(lang),
        );
    }
    if !manual.is_empty() {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_AMBIGUOUS)
                .arg("service", target.label())
                .arg("batches", format!("{manual:?}"))
                .arg("plan", &plan_id)
                .text(lang),
        );
    }

    let db: DbHandle = app.services.db.clone();
    let tx: LogTx = app.online.sync_log_tx.clone();
    let effects: EffectTx = app.online.sync_effect_tx.clone();
    tokio::spawn(async move {
        // Strażnik zwalnia usługę dopiero po raporcie końcowym.
        let run = run;
        let report = execute_plan(
            plan,
            checkpoint,
            transport,
            credentials,
            db,
            tx.clone(),
            effects,
            &run,
            lang,
        )
        .await;
        let message = final_report_message(&report, lang);
        let _ = tx.send((message, report.status.is_success()));
        drop(run);
    });
}

/// Wynik, który reprezentuje **już zapisany** stan paczki przy wznawianiu.
///
/// Dzięki temu [`run_plan`] zachowuje spójny rachunek rekordów, a żadna paczka
/// w stanie terminalnym nie jest wysyłana ponownie.
fn outcome_for_persisted_state(state: BatchState) -> BatchOutcome {
    match state {
        BatchState::Completed => BatchOutcome::Accepted,
        BatchState::Rejected => BatchOutcome::Rejected {
            detail: "wynik zapisany w checkpoincie".to_string(),
        },
        BatchState::Cancelled => BatchOutcome::Cancelled,
        BatchState::PartiallyAccepted => BatchOutcome::PartiallyAccepted {
            rejected: 0,
            detail: "wynik czesciowy zapisany w checkpoincie".to_string(),
        },
        BatchState::Unknown | BatchState::InFlight | BatchState::Committing => {
            BatchOutcome::Unknown {
                detail: "wynik niejednoznaczny zapisany w checkpoincie".to_string(),
            }
        }
        BatchState::RecoveryRequired => BatchOutcome::Unknown {
            detail: "paczka wymaga recznego rozstrzygniecia".to_string(),
        },
        BatchState::Planned | BatchState::Prepared | BatchState::Accepted => {
            BatchOutcome::Unknown {
                detail: "stan paczki nie pozwala na wysylke".to_string(),
            }
        }
    }
}

async fn execute_plan(
    plan: UploadPlan,
    checkpoint: BatchCheckpointSet,
    transport: Transport,
    credentials: UploadCredentialsSnapshot,
    db: DbHandle,
    tx: LogTx,
    effects: EffectTx,
    run: &UploadRun,
    lang: Language,
) -> UploadRunReport {
    let cancel = run.cancel_flag();
    let tracker = run.tracker();
    let target = plan.target();
    let journal_id = plan.journal_id().clone();
    let plan_id = plan.plan_id().to_string();
    let persisted_states: std::collections::BTreeMap<usize, BatchState> = checkpoint
        .batches
        .iter()
        .map(|batch| (batch.ordinal, batch.state))
        .collect();

    let send = |batch: crate::cloud::upload_plan::PlanBatch| {
        let transport = transport.clone();
        let credentials = credentials.clone();
        let db = db.clone();
        let tx = tx.clone();
        let effects = effects.clone();
        let journal_id = journal_id.clone();
        let plan_id = plan_id.clone();
        let persisted_state = persisted_states
            .get(&batch.index())
            .copied()
            .unwrap_or(BatchState::Planned);
        let tracker = tracker.clone();
        async move {
            // F-04: każda zakończona paczka (także pominięta) przesuwa pasek postępu.
            let outcome = async move {
                // Paczka o trwałym stanie terminalnym lub niejednoznacznym nigdy nie
                // jest wysyłana ponownie.
                match recovery_action(persisted_state) {
                    RecoveryAction::NeverResend | RecoveryAction::ManualReconciliation => {
                        let outcome = outcome_for_persisted_state(persisted_state);
                        let _ = tx.send((
                            Msg::new(key::SYNC_UPLOAD_BATCH_SKIPPED)
                                .arg("service", target.label())
                                .arg("n", batch.number())
                                .arg("total", batch.total_batches())
                                .arg("state", persisted_state)
                                .arg("action", recovery_action(persisted_state).as_str())
                                .text(lang),
                            false,
                        ));
                        return outcome;
                    }
                    RecoveryAction::CommitLocalOnly => {
                        // Dowód akceptacji jest trwały: dokańczamy wyłącznie lokalny
                        // zapis statusu i daty, bez ponownej wysyłki.
                        let committed = {
                            let plan_id = plan_id.clone();
                            let ordinal = batch.index();
                            db_write(&db, move |db| {
                                db.commit_batch_acceptance_with_dates(
                                    &plan_id,
                                    ordinal,
                                    checkpoint_now(),
                                )
                                .map_err(|error| error.to_string())
                            })
                            .await
                        };
                        return match committed {
                            Ok(_) => {
                                // B-03: status wysyłki nie zmienia dyplomów ani `LogIndex` —
                                // wyłącznie wiersze w cache stron.
                                let _ = effects
                                    .send(SyncEffect::InvalidateRows(batch.record_ids().to_vec()));
                                let _ = tx.send((
                                    Msg::new(key::SYNC_UPLOAD_BATCH_COMMITTED)
                                        .arg("service", target.label())
                                        .arg("n", batch.number())
                                        .arg("total", batch.total_batches())
                                        .text(lang),
                                    true,
                                ));
                                BatchOutcome::Accepted
                            }
                            Err(detail) => {
                                let _ = tx.send((
                                    Msg::new(key::SYNC_UPLOAD_BATCH_COMMIT_FAILED)
                                        .arg("service", target.label())
                                        .arg("n", batch.number())
                                        .arg("total", batch.total_batches())
                                        .arg("detail", &detail)
                                        .text(lang),
                                    false,
                                ));
                                BatchOutcome::Failed { detail }
                            }
                        };
                    }
                    RecoveryAction::FailClosedUnknown => {
                        // `InFlight` po restarcie nigdy nie jest sukcesem.
                        let outcome = outcome_for_persisted_state(persisted_state);
                        let _ = tx.send((
                            Msg::new(key::SYNC_UPLOAD_BATCH_UNKNOWN)
                                .arg("service", target.label())
                                .arg("n", batch.number())
                                .arg("total", batch.total_batches())
                                .arg("state", persisted_state)
                                .text(lang),
                            false,
                        ));
                        return outcome;
                    }
                    RecoveryAction::Resume => {}
                }

                let _ = tx.send((
                    Msg::new(key::SYNC_UPLOAD_BATCH_SENDING)
                        .arg("service", target.label())
                        .arg("index", batch.number())
                        .arg("total", batch.total_batches())
                        .arg("count", batch.count())
                        .text(lang),
                    false,
                ));
                let outcome = execute_batch(
                    &plan_id,
                    target,
                    &transport,
                    &credentials,
                    &journal_id,
                    batch.index(),
                    batch.record_ids().to_vec(),
                    db,
                    effects,
                )
                .await;
                let _ = tx.send((
                    Msg::new(key::SYNC_UPLOAD_BATCH_RESULT)
                        .arg("service", target.label())
                        .arg("index", batch.number())
                        .arg("total", batch.total_batches())
                        .arg("result", describe_outcome(&outcome, lang))
                        .text(lang),
                    outcome.is_accepted(),
                ));
                outcome
            }
            .await;
            tracker.batch_finished();
            outcome
        }
    };

    run_plan(&plan, &cancel, send).await
}

async fn execute_batch(
    plan_id: &str,
    target: UploadTarget,
    transport: &Transport,
    credentials: &UploadCredentialsSnapshot,
    journal_id: &JournalId,
    ordinal: usize,
    record_ids: Vec<i64>,
    db: DbHandle,
    effects: EffectTx,
) -> BatchOutcome {
    let expected = record_ids.len();

    // 1. Materializacja ładunku — wyłącznie z tego dziennika i w kolejności planu.
    //    Stan paczki pozostaje `Planned`, dopóki ładunek nie jest kompletny:
    //    brak wysyłki nie może zostawić trwałego śladu „w locie”.
    let qsos = {
        let (journal, ids) = (journal_id.clone(), record_ids.clone());
        let fetched = db_read(&db, move |db| {
            db.get_qsos_by_ids_for_journal(&journal, &ids)
                .map_err(|error| error.to_string())
        })
        .await;
        match fetched {
            Ok(qsos) => qsos,
            Err(detail) => return BatchOutcome::Failed { detail },
        }
    };
    if qsos.len() != expected {
        return BatchOutcome::Failed {
            detail: format!(
                "record set changed since plan creation (expected {expected}, got {})",
                qsos.len()
            ),
        };
    }

    let adif = crate::core::adif::export_adif(&qsos, "SPLogbook", &credentials.station_callsign);
    let payload_digest = compute_payload_digest(adif.as_bytes());

    // 2. `Planned → Prepared`: ładunek jest gotowy, attempt_id związany.
    // 3. `Prepared → InFlight`: od tego momentu przerwanie procesu oznacza
    //    `Unknown` po restarcie — nigdy `Accepted`.
    let started = {
        let plan_id = plan_id.to_string();
        db_write(&db, move |db| {
            db.prepare_upload_batch(&plan_id, ordinal, &payload_digest, checkpoint_now())
                .map_err(|error| error.to_string())?;
            db.start_upload_batch(&plan_id, ordinal, checkpoint_now())
                .map_err(|error| error.to_string())?;
            Ok::<(), String>(())
        })
        .await
    };
    if let Err(detail) = started {
        return BatchOutcome::Failed { detail };
    }

    // 2. Transport — bez automatycznego ponawiania.
    let outcome = match transport {
        Transport::Tqsl => {
            match run_tqsl_async(
                &credentials.lotw_tqsl_path,
                &credentials.lotw_station_location,
                &adif,
            )
            .await
            {
                Ok(run) => tqsl_batch_outcome(&run),
                Err(TqslSpawnError::Spawn(detail) | TqslSpawnError::Io(detail)) => {
                    BatchOutcome::Failed { detail }
                }
            }
        }
        Transport::Eqsl => {
            let client = crate::cloud::eqsl::EqslClient::new(
                &credentials.eqsl_username,
                &credentials.eqsl_password,
            );
            match client.upload_adif(&adif).await {
                Ok(submission) => {
                    let classification = crate::cloud::eqsl::classify_eqsl_response(
                        submission.http_status,
                        &submission.body,
                    );
                    crate::cloud::eqsl::eqsl_batch_outcome(&classification, expected)
                }
                Err(crate::cloud::eqsl::EqslSubmitError::Timeout) => BatchOutcome::TimedOut {
                    detail: "eQSL: przekroczono limit czasu".to_string(),
                },
                Err(error) => BatchOutcome::Failed {
                    detail: error.to_string(),
                },
            }
        }
        Transport::AdifRequest => match target {
            UploadTarget::ClubLog => {
                let client = crate::cloud::clublog::ClubLogClient::new();
                match client
                    .upload_adif(
                        &credentials.clublog_callsign,
                        &credentials.clublog_email,
                        &credentials.clublog_password,
                        &credentials.clublog_api_key,
                        &adif,
                    )
                    .await
                {
                    Ok(_) => BatchOutcome::Accepted,
                    Err(error) => BatchOutcome::Failed {
                        detail: error.to_string(),
                    },
                }
            }
            UploadTarget::Qrz => {
                match crate::cloud::qrz::QrzClient::upload_to_logbook(
                    &credentials.qrz_api_key,
                    &adif,
                )
                .await
                {
                    Ok(_) => BatchOutcome::Accepted,
                    Err(error) => BatchOutcome::Failed {
                        detail: error.to_string(),
                    },
                }
            }
            _ => BatchOutcome::Failed {
                detail: "unsupported ADIF transport".to_string(),
            },
        },
        Transport::PerQso => execute_per_qso(target, credentials, &qsos).await,
        #[cfg(test)]
        Transport::Recording(sent) => {
            sent.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(ordinal);
            BatchOutcome::Accepted
        }
    };

    // 3. Zapis wyniku do trwałego checkpointu. Stan docelowy wynika wyłącznie
    //    z dowodu zwróconego przez transport; błąd transportu jest zapisywany
    //    jako `Unknown`, bo nie dowodzi, że żądanie nie dotarło do usługi.
    let snapshot = OutcomeSnapshot::from_outcome(&outcome, expected);
    let recorded = {
        let plan_id = plan_id.to_string();
        db_write(&db, move |db| {
            db.record_upload_batch_outcome(&plan_id, ordinal, snapshot, checkpoint_now())
                .map_err(|error| error.to_string())
        })
        .await
    };
    if let Err(detail) = recorded {
        return BatchOutcome::Failed { detail };
    }

    // 4. Lokalny commit statusu **i daty** — wyłącznie po dowodzie akceptacji
    //    całej paczki, w jednej transakcji ze stanem paczki i planu.
    //    `affected == expected` jest wymuszane wewnątrz transakcji; rozbieżność
    //    wycofuje całość i paczka nie może zostać uznana za sukces.
    if !outcome.is_accepted() {
        return outcome;
    }
    let committed = {
        let plan_id_for_commit = plan_id.to_string();
        db_write(&db, move |db| {
            db.commit_batch_acceptance_with_dates(&plan_id_for_commit, ordinal, checkpoint_now())
                .map_err(|error| error.to_string())
        })
        .await
    };
    match committed {
        Ok(_) => {
            // B-03: `*_qsl_sent` nie zmienia dyplomów ani `LogIndex` — bez pełnej przebudowy,
            // tylko odświeżenie tych wierszy w cache stron.
            let _ = effects.send(SyncEffect::InvalidateRows(record_ids));
            BatchOutcome::Accepted
        }
        Err(detail) => {
            // Trwały dowód istnieje, ale lokalny zapis się nie powiódł —
            // paczka musi wymagać rozstrzygnięcia, nigdy cichego sukcesu.
            let plan_id = plan_id.to_string();
            let _ = db_write(&db, move |db| {
                db.mark_batch_recovery_required(
                    &plan_id,
                    ordinal,
                    crate::cloud::upload_checkpoint::ErrorClass::RowCountMismatch,
                    checkpoint_now(),
                )
                .map_err(|error| error.to_string())
            })
            .await;
            BatchOutcome::Failed { detail }
        }
    }
}

async fn execute_per_qso(
    target: UploadTarget,
    credentials: &UploadCredentialsSnapshot,
    qsos: &[crate::core::qso::QsoRecord],
) -> BatchOutcome {
    let mut succeeded = 0usize;
    let mut last_error = String::new();

    for qso in qsos {
        // `Option<String>` zamiast `Result<_, String>`: moduły domenowe nie
        // mogą używać tekstowego typu błędu (guard `no_string_errors_in_domain`).
        let failure: Option<String> = match target {
            UploadTarget::HamQth => {
                let client = crate::cloud::hamqth::HamQthClient::new(
                    credentials.hamqth_username.clone(),
                    credentials.hamqth_password.clone(),
                );
                client
                    .upload_qso(qso)
                    .await
                    .err()
                    .map(|error| error.to_string())
            }
            UploadTarget::Cloudlog => {
                let station_id = if credentials.cloudlog_station_id.trim().is_empty() {
                    "1".to_string()
                } else {
                    credentials.cloudlog_station_id.trim().to_string()
                };
                let client = crate::cloud::cloudlog::CloudlogClient::new(
                    &credentials.cloudlog_url,
                    credentials.cloudlog_api_key.clone(),
                    station_id,
                );
                client
                    .upload_qso(qso)
                    .await
                    .err()
                    .map(|error| error.to_string())
            }
            UploadTarget::HrdLog => {
                let client = crate::cloud::hrdlog::HrdlogClient::new(
                    credentials.hrdlog_username.clone(),
                    credentials.hrdlog_upload_code.clone(),
                );
                client
                    .upload_qso(qso)
                    .await
                    .err()
                    .map(|error| error.to_string())
            }
            _ => Some("unsupported per-QSO service".to_string()),
        };
        match failure {
            None => succeeded += 1,
            Some(error) => last_error = error,
        }
    }

    if succeeded == qsos.len() && !qsos.is_empty() {
        BatchOutcome::Accepted
    } else if succeeded == 0 {
        BatchOutcome::Failed { detail: last_error }
    } else {
        BatchOutcome::PartiallyAccepted {
            rejected: qsos.len() - succeeded,
            detail: last_error,
        }
    }
}

fn describe_outcome(outcome: &BatchOutcome, lang: Language) -> String {
    match outcome {
        BatchOutcome::Accepted => Msg::new(key::SYNC_UPLOAD_OUTCOME_ACCEPTED).text(lang),
        BatchOutcome::PartiallyAccepted { rejected, .. } => {
            Msg::new(key::SYNC_UPLOAD_OUTCOME_PARTIAL)
                .arg("rejected", rejected)
                .text(lang)
        }
        BatchOutcome::NoRecordsProcessed { .. } => {
            Msg::new(key::SYNC_UPLOAD_OUTCOME_NO_RECORDS).text(lang)
        }
        BatchOutcome::Rejected { .. } => Msg::new(key::SYNC_UPLOAD_OUTCOME_REJECTED).text(lang),
        BatchOutcome::Unknown { .. } => Msg::new(key::SYNC_UPLOAD_OUTCOME_UNKNOWN).text(lang),
        BatchOutcome::TimedOut { .. } => Msg::new(key::SYNC_UPLOAD_OUTCOME_TIMEOUT).text(lang),
        BatchOutcome::Failed { .. } => Msg::new(key::SYNC_UPLOAD_OUTCOME_FAILED).text(lang),
        BatchOutcome::Cancelled => Msg::new(key::SYNC_UPLOAD_OUTCOME_CANCELLED).text(lang),
    }
}

fn final_report_message(report: &UploadRunReport, lang: Language) -> String {
    let service = report.target.label();
    match report.status {
        crate::cloud::upload_plan::RunStatus::Complete => Msg::new(key::SYNC_UPLOAD_COMPLETE)
            .arg("service", service)
            .arg("count", report.total_records)
            .arg("batches", report.batch_count)
            .arg("plan", &report.plan_id)
            .text(lang),
        crate::cloud::upload_plan::RunStatus::Partial => Msg::new(key::SYNC_UPLOAD_PARTIAL)
            .arg("service", service)
            .arg("accepted", report.accepted_records)
            .arg("rejected", report.rejected_records)
            .arg("unknown", report.unknown_records)
            .arg("failed", report.failed_records)
            .arg("plan", &report.plan_id)
            .text(lang),
        crate::cloud::upload_plan::RunStatus::Cancelled => Msg::new(key::SYNC_UPLOAD_CANCELLED)
            .arg("service", service)
            .arg("accepted", report.accepted_records)
            .arg("not_attempted", report.not_attempted_records)
            .text(lang),
        crate::cloud::upload_plan::RunStatus::Failed => Msg::new(key::SYNC_UPLOAD_FAILED)
            .arg("service", service)
            .arg("failed", report.failed_records)
            .arg("unknown", report.unknown_records)
            .arg("rejected", report.rejected_records)
            .text(lang),
        crate::cloud::upload_plan::RunStatus::Empty => Msg::new(key::SYNC_UPLOAD_NOTHING_TO_SEND)
            .arg("service", service)
            .arg("journal", report.journal_id.as_str())
            .text(lang),
    }
}

/// Wspólny punkt wejścia dla wszystkich usług: buduje plan i uruchamia wysyłkę.
pub(crate) fn start_upload(
    app: &mut SpLogApp,
    target: UploadTarget,
    transport: Transport,
    credentials: UploadCredentialsSnapshot,
    lang: Language,
) {
    match build_plan(app, target, SelectionPolicy::PendingOnly) {
        Ok(plan) => run_upload(app, plan, transport, credentials, lang),
        Err(error) => {
            let message = start_error_message(lang, target, &error);
            push_log(app, message);
        }
    }
}

/// F-20R: odtwarza trwałe checkpointy uploadu po restarcie.
///
/// Wyłącznie operacje lokalne: żadnego transportu, żadnego ponowienia.
/// `InFlight` → `Unknown`, `Committing` → `RecoveryRequired`, `Accepted` →
/// dokończenie lokalnego zapisu statusu i daty z trwałego dowodu, `Completed` →
/// nigdy nie wysyłane ponownie.
///
/// Zwraca plany przerwane przed końcem (F-07), które operator może wznowić albo odrzucić.
pub(crate) fn recover_upload_checkpoints_after_restart(
    db: &crate::core::database::DbHandle,
    logs: &mut Vec<String>,
    lang: Language,
) -> Vec<InterruptedUploadPlan> {
    let now = crate::cloud::scheduler::now_unix();
    let recovered = db
        .write_blocking(move |db| Ok(db.recover_upload_checkpoints(now)))
        .unwrap_or_else(|error| Err(handle_error(&error)));
    let reports = match recovered {
        Ok(reports) => reports,
        Err(error) => {
            log::error!("F-20R: recovery checkpointow uploadu nie powiodlo sie: {error}");
            return Vec::new();
        }
    };
    for report in reports {
        if report.batches_recovered_to_unknown > 0 {
            let message = Msg::new(key::SYNC_UPLOAD_RECOVERED_UNKNOWN)
                .arg("service", report.target.label())
                .arg("count", report.batches_recovered_to_unknown)
                .arg("plan", &report.plan_id)
                .text(lang);
            log::warn!("{message}");
            logs.push(message);
        }
        if report.batches_committed_locally > 0 {
            let message = Msg::new(key::SYNC_UPLOAD_RECOVERED_COMMITTED)
                .arg("service", report.target.label())
                .arg("count", report.batches_committed_locally)
                .arg("plan", &report.plan_id)
                .text(lang);
            log::info!("{message}");
            logs.push(message);
        }
        if report.needs_manual_reconciliation() {
            let message = Msg::new(key::SYNC_UPLOAD_NEEDS_MANUAL)
                .arg("service", report.target.label())
                .arg("plan", &report.plan_id)
                .arg("count", report.batches_requiring_manual_reconciliation)
                .text(lang);
            log::warn!("{message}");
            logs.push(message);
        }
    }
    let interrupted = load_interrupted_plans(db);
    if !interrupted.is_empty() {
        let message = Msg::new(key::SYNC_INTERRUPTED_FOUND)
            .arg("count", interrupted.len())
            .text(lang);
        log::info!("{message}");
        logs.push(message);
    }
    interrupted
}

/// Przerwane plany z bazy (F-07); błąd bazy daje pustą listę i wpis w logu.
fn load_interrupted_plans(db: &crate::core::database::DbHandle) -> Vec<InterruptedUploadPlan> {
    db.read_blocking(|db| Ok(db.interrupted_upload_plans()))
        .unwrap_or_else(|error| Err(handle_error(&error)))
        .unwrap_or_else(|error| {
            log::error!("F-07: lista przerwanych wysylek niedostepna: {error}");
            Vec::new()
        })
}

/// Odświeża listę przerwanych planów w oknie Online Sync (F-07).
pub(crate) fn refresh_interrupted_plans(app: &mut SpLogApp) {
    app.online.interrupted_plans = load_interrupted_plans(&app.services.db);
    let listed = |id: &String| {
        app.online
            .interrupted_plans
            .iter()
            .any(|item| item.plan.plan_id == *id)
    };
    if !app.online.pending_discard.as_ref().is_some_and(listed) {
        app.online.pending_discard = None;
    }
}

/// Wznawia przerwany plan (F-07): odtwarza dokładnie zapisany plan i wysyła wyłącznie
/// paczki, które jeszcze nie poszły. Paczki zakończone nie są wysyłane ponownie, a paczki
/// o niepewnym wyniku są pomijane (decyzję podejmuje [`execute_plan`] ze stanu trwałego).
pub(crate) fn resume_interrupted_plan(app: &mut SpLogApp, plan_id: &str, lang: Language) {
    let id = plan_id.to_string();
    let restored = app
        .services
        .db
        .write_blocking(move |db| Ok(db.restore_interrupted_upload_plan(&id)))
        .unwrap_or_else(|error| Err(handle_error(&error)));
    match restored {
        Ok((plan, _checkpoint)) => {
            let target = plan.target();
            push_log(
                app,
                Msg::new(key::SYNC_RESUME_STARTED)
                    .arg("service", target.label())
                    .arg("plan", plan_id)
                    .text(lang),
            );
            let credentials = UploadCredentialsSnapshot::from_app(app);
            run_upload(app, plan, transport_for(target), credentials, lang);
        }
        Err(CheckpointError::RecordsAlreadySent { count, .. }) => push_log(
            app,
            Msg::new(key::SYNC_RESUME_ALREADY_SENT)
                .arg("plan", plan_id)
                .arg("count", count)
                .text(lang),
        ),
        Err(error) => push_log(
            app,
            Msg::new(key::SYNC_RESUME_FAILED)
                .arg("plan", plan_id)
                .arg("err", error)
                .text(lang),
        ),
    }
    refresh_interrupted_plans(app);
}

/// Odrzuca przerwany plan (F-07): jego niewysłane paczki zostają anulowane i nie są
/// wysyłane. Zapis planu i wyniki zakończonych paczek zostają w bazie.
pub(crate) fn discard_interrupted_plan(app: &mut SpLogApp, plan_id: &str, lang: Language) {
    app.online.pending_discard = None;
    let target = app
        .online
        .interrupted_plans
        .iter()
        .find(|item| item.plan.plan_id == plan_id)
        .map(|item| item.plan.target);
    if let Some(target) = target
        && app.online.uploads.progress(target).is_some()
    {
        push_log(
            app,
            Msg::new(key::SYNC_UPLOAD_ALREADY_RUNNING)
                .arg("service", target.label())
                .text(lang),
        );
        return;
    }
    let (id, now) = (plan_id.to_string(), checkpoint_now());
    let cancelled = app
        .services
        .db
        .write_blocking(move |db| Ok(db.cancel_upload_plan(&id, now)))
        .unwrap_or_else(|error| Err(handle_error(&error)));
    let message = match cancelled {
        Ok(plan) => Msg::new(key::SYNC_PLAN_DISCARDED)
            .arg("service", plan.target.label())
            .arg("plan", plan_id),
        Err(error) => Msg::new(key::SYNC_DISCARD_FAILED)
            .arg("plan", plan_id)
            .arg("err", error),
    };
    push_log(app, message.text(lang));
    refresh_interrupted_plans(app);
}
#[cfg(test)]
mod tests {
    use super::*;

    fn credentials() -> UploadCredentialsSnapshot {
        UploadCredentialsSnapshot {
            station_callsign: "TSTSTN".into(),
            lotw_tqsl_path: "/nonexistent/tqsl".into(),
            lotw_station_location: "TEST_LOCATION".into(),
            eqsl_username: "TSTUSER".into(),
            eqsl_password: "TEST_SECRET_DO_NOT_USE_EQSL".into(),
            clublog_callsign: "TSTUSER".into(),
            clublog_email: "test@example.invalid".into(),
            clublog_password: "TEST_SECRET_DO_NOT_USE_CLUBLOG".into(),
            clublog_api_key: "TEST_SECRET_DO_NOT_USE_CLUBKEY".into(),
            qrz_api_key: "TEST_SECRET_DO_NOT_USE_QRZKEY".into(),
            hamqth_username: "TSTUSER".into(),
            hamqth_password: "TEST_SECRET_DO_NOT_USE_HAMQTH".into(),
            cloudlog_url: "http://127.0.0.1:1".into(),
            cloudlog_api_key: "TEST_SECRET_DO_NOT_USE_CLOUDLOG".into(),
            cloudlog_station_id: "1".into(),
            hrdlog_username: "TSTUSER".into(),
            hrdlog_upload_code: "TEST_SECRET_DO_NOT_USE_HRDLOG".into(),
        }
    }

    #[test]
    fn credentials_debug_redacts_every_secret() {
        let text = format!("{:?}", credentials());
        assert!(!text.contains("TEST_SECRET_DO_NOT_USE"));
        assert!(text.contains("<redacted>"));
        assert!(text.contains("TSTUSER"));
    }

    #[test]
    fn outcome_descriptions_are_localized_and_never_claim_success_for_failures() {
        let lang = Language::Pl;
        assert_ne!(describe_outcome(&BatchOutcome::Cancelled, lang), "");
        for outcome in [
            BatchOutcome::PartiallyAccepted {
                rejected: 1,
                detail: String::new(),
            },
            BatchOutcome::NoRecordsProcessed {
                detail: String::new(),
            },
            BatchOutcome::Rejected {
                detail: String::new(),
            },
            BatchOutcome::Unknown {
                detail: String::new(),
            },
            BatchOutcome::TimedOut {
                detail: String::new(),
            },
            BatchOutcome::Failed {
                detail: String::new(),
            },
        ] {
            assert!(!outcome.is_accepted());
            assert_ne!(describe_outcome(&outcome, lang), "");
        }
        assert_eq!(
            describe_outcome(&BatchOutcome::Accepted, lang),
            describe_outcome(&BatchOutcome::Accepted, lang)
        );
    }

    #[test]
    fn start_error_for_missing_journal_uses_the_journal_key() {
        let message = start_error_message(
            Language::Pl,
            UploadTarget::Lotw,
            &UploadStartError::Plan(PlanError::MissingJournal),
        );
        assert!(message.contains("LoTW"));
        assert_ne!(message, "");
    }

    // ---------------------------------------------------------------------------------
    // F-07: wznawianie przerwanych planów z checkpointów F20-R1
    // ---------------------------------------------------------------------------------

    use crate::cloud::upload_checkpoint::OutcomeSnapshot;
    use crate::core::qso::QsoRecord;

    const F07_JOURNAL: &str = "F07_A";

    /// Baza w pamięci z `count` syntetycznymi QSO w jednym dzienniku.
    fn f07_db(count: usize) -> LogDatabase {
        let db = LogDatabase::open_in_memory().expect("in-memory database");
        db.create_journal(&crate::core::database::Journal {
            id: F07_JOURNAL.to_string(),
            name: "F07".to_string(),
            station_callsign: "TSTSTN".to_string(),
            operator: "TSTOP".to_string(),
            my_gridsquare: "JO90AA".to_string(),
            my_pga: String::new(),
            description: "synthetic F-07 fixture".to_string(),
            is_default: true,
        })
        .expect("journal");
        let qsos: Vec<QsoRecord> = (0..count)
            .map(|index| {
                let mut qso = QsoRecord::new(format!("TST{index:03}"), "20m", "CW");
                qso.journal_id = Some(F07_JOURNAL.to_string());
                qso.qso_date = format!("202601{:02}", index + 1);
                qso.time_on = "120000".to_string();
                qso
            })
            .collect();
        db.batch_insert_qsos(&qsos).expect("insert");
        db
    }

    fn f07_plan(db: &LogDatabase, attempt: &str, batch_size: usize) -> UploadPlan {
        let journal = JournalId::new(F07_JOURNAL).expect("journal id");
        let records = db
            .select_upload_candidates_for_journal(&journal, UploadTarget::Lotw)
            .expect("candidates");
        UploadPlan::build(
            UploadTarget::Lotw,
            journal,
            SelectionPolicy::PendingOnly,
            attempt,
            1_700_000_000,
            records,
            batch_size,
        )
        .expect("plan")
    }

    /// Paczka przyjęta przez usługę i zatwierdzona lokalnie (`Completed`).
    fn f07_commit(db: &LogDatabase, plan_id: &str, ordinal: usize, now: u64) {
        db.prepare_upload_batch(plan_id, ordinal, "payload-digest", now)
            .expect("prepare");
        db.start_upload_batch(plan_id, ordinal, now + 1)
            .expect("start");
        let count = db.load_batch(plan_id, ordinal).expect("batch").record_count;
        db.record_upload_batch_outcome(
            plan_id,
            ordinal,
            OutcomeSnapshot::from_outcome(&BatchOutcome::Accepted, count),
            now + 2,
        )
        .expect("accepted");
        let batch = db
            .commit_batch_acceptance_with_dates(plan_id, ordinal, now + 3)
            .expect("commit");
        assert_eq!(batch.state, BatchState::Completed);
    }

    /// Paczka 1 z 3 zatwierdzona przed przerwaniem: po restarcie lista pokazuje plan,
    /// a wznowienie wysyła wyłącznie paczki 2 i 3 — paczka 1 nie jest duplikowana.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn f07_resume_sends_only_batches_two_and_three_after_a_restart() {
        let db = f07_db(6);
        let plan = f07_plan(&db, "attempt-f07", 2);
        assert_eq!(plan.batch_count(), 3);
        db.open_or_create_upload_checkpoint(&plan)
            .expect("checkpoint");
        f07_commit(&db, plan.plan_id(), 0, 1_700_000_010);

        // Restart: recovery jest lokalne i niczego nie wysyła.
        db.recover_upload_checkpoints(1_700_000_100)
            .expect("recovery");
        let listed = db.interrupted_upload_plans().expect("list");
        assert_eq!(listed.len(), 1);
        let item = &listed[0];
        assert_eq!(item.plan.plan_id, plan.plan_id());
        assert_eq!(item.plan.target, UploadTarget::Lotw);
        assert_eq!((item.completed_batches, item.completed_records), (1, 2));
        assert_eq!((item.remaining_batches, item.remaining_records), (2, 4));
        assert_eq!(item.manual_batches, 0);

        // Plan odtworzony z checkpointu jest dokładnie zapisanym planem.
        let (restored, checkpoint) = db
            .restore_interrupted_upload_plan(plan.plan_id())
            .expect("restore");
        assert_eq!(restored.plan_id(), plan.plan_id());
        assert_eq!(restored.record_ids(), plan.record_ids());
        assert_eq!(restored.batch_size(), 2);
        assert_eq!(checkpoint.resumable_ordinals(), vec![1, 2]);

        let db = DbHandle::new(Arc::new(Mutex::new(db)));
        let activity = crate::gui::state::online_sync::UploadActivity::default();
        let run = activity
            .begin(UploadTarget::Lotw, restored.batch_count())
            .expect("run");
        let (tx, rx) = std::sync::mpsc::channel();
        let (effects_tx, effects_rx) = std::sync::mpsc::channel();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let report = execute_plan(
            restored,
            checkpoint,
            Transport::Recording(sent.clone()),
            credentials(),
            db.clone(),
            tx,
            effects_tx,
            &run,
            Language::En,
        )
        .await;
        assert_eq!(
            *sent.lock().unwrap(),
            vec![1, 2],
            "only batches 2 and 3 may be sent"
        );
        assert_eq!(report.accepted_records, 6);
        assert!(report.status.is_success());
        assert_eq!(
            activity
                .progress(UploadTarget::Lotw)
                .map(|p| p.done_batches),
            Some(3)
        );
        drop(run);
        let log: Vec<String> = rx.try_iter().map(|(text, _)| text).collect();
        assert!(log.iter().any(|line| line.contains("1/3")), "{log:?}");
        // `10B.1b` (B-03): wysłane paczki unieważniają wyłącznie swoje wiersze w cache stron —
        // żadna nie zleca pełnej przebudowy dziennika.
        let effects: Vec<SyncEffect> = effects_rx.try_iter().collect();
        let mut invalidated: Vec<i64> = effects
            .iter()
            .flat_map(|effect| match effect {
                SyncEffect::InvalidateRows(ids) => ids.clone(),
                SyncEffect::RebuildLog | SyncEffect::ReloadLotwUsers | SyncEffect::ReloadEqslAg => {
                    panic!("an upload must not reload anything")
                }
            })
            .collect();
        invalidated.sort_unstable();
        let mut expected_ids = plan.record_ids()[2..].to_vec();
        expected_ids.sort_unstable();
        assert_eq!(invalidated, expected_ids, "batches 2 and 3 only");

        let guard = db.legacy_writer().lock().unwrap();
        let after = guard
            .load_upload_checkpoint_set(plan.plan_id())
            .expect("after");
        assert_eq!(after.plan.state, PlanState::Completed);
        assert!(after.all_batches_completed());
        // Paczka 1 zachowuje datę zakończenia z pierwszej wysyłki.
        assert_eq!(after.batches[0].completed_at, Some(1_700_000_013));
        assert_eq!(guard.interrupted_upload_plans().expect("list").len(), 0);
        assert!(
            guard
                .restore_interrupted_upload_plan(plan.plan_id())
                .is_err(),
            "a completed plan cannot be resumed"
        );
        // Wszystkie 6 QSO mają status wysłania LoTW, żadne nie zostało kandydatem.
        let journal = JournalId::new(F07_JOURNAL).unwrap();
        assert_eq!(
            guard
                .select_upload_candidates_for_journal(&journal, UploadTarget::Lotw)
                .unwrap()
                .len(),
            0
        );
    }

    /// QSO z pozostałych paczek wysłał w międzyczasie inny plan: wznowienie jest
    /// odrzucane (byłby duplikat), a odrzucenie planu usuwa go z listy.
    #[test]
    fn f07_resume_is_refused_when_another_plan_already_sent_the_remaining_qsos() {
        let db = f07_db(6);
        let first = f07_plan(&db, "attempt-first", 2);
        db.open_or_create_upload_checkpoint(&first).expect("first");
        f07_commit(&db, first.plan_id(), 0, 1_700_000_010);

        // Nowe kliknięcie „wyślij” buduje plan z 4 pozostałych QSO i wysyła go w całości.
        let second = f07_plan(&db, "attempt-second", 2);
        assert_ne!(second.plan_id(), first.plan_id());
        assert_eq!(second.total_records(), 4);
        db.open_or_create_upload_checkpoint(&second)
            .expect("second");
        f07_commit(&db, second.plan_id(), 0, 1_700_000_020);
        f07_commit(&db, second.plan_id(), 1, 1_700_000_030);

        assert_eq!(
            db.restore_interrupted_upload_plan(first.plan_id()),
            Err(CheckpointError::RecordsAlreadySent {
                plan_id: first.plan_id().to_string(),
                count: 4,
            })
        );
        let listed = db.interrupted_upload_plans().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].plan.plan_id, first.plan_id());

        db.cancel_upload_plan(first.plan_id(), 1_700_000_040)
            .expect("discard");
        assert_eq!(db.interrupted_upload_plans().expect("list").len(), 0);
        assert!(matches!(
            db.restore_interrupted_upload_plan(first.plan_id()),
            Err(CheckpointError::PlanConflict { .. })
        ));
    }

    /// Plan, który nigdy nie wystartował, wraca ze stałym rozmiarem paczki usługi;
    /// paczka o niepewnym wyniku jest liczona osobno i nie jest wznawiana.
    #[test]
    fn f07_restored_plan_keeps_the_service_batch_size_and_counts_uncertain_batches() {
        let db = f07_db(3);
        let plan = f07_plan(&db, "attempt-single", UploadTarget::Lotw.batch_size());
        assert_eq!(plan.batch_count(), 1);
        db.open_or_create_upload_checkpoint(&plan)
            .expect("checkpoint");
        let listed = db.interrupted_upload_plans().expect("list");
        assert_eq!(listed[0].remaining_batches, 1);
        let (restored, _) = db
            .restore_interrupted_upload_plan(plan.plan_id())
            .expect("restore");
        assert_eq!(restored.batch_size(), UploadTarget::Lotw.batch_size());
        assert_eq!(restored.plan_id(), plan.plan_id());
        assert_eq!(restored.record_ids(), plan.record_ids());
        assert_eq!(restored.attempt_id(), "attempt-single");

        // Paczka w locie przy przerwaniu → Unknown po restarcie: nie ma czego wznawiać.
        db.prepare_upload_batch(plan.plan_id(), 0, "payload-digest", 1_700_000_010)
            .expect("prepare");
        db.start_upload_batch(plan.plan_id(), 0, 1_700_000_011)
            .expect("start");
        db.recover_upload_checkpoints(1_700_000_100)
            .expect("recovery");
        assert_eq!(db.interrupted_upload_plans().expect("list").len(), 0);
        assert_eq!(
            db.restore_interrupted_upload_plan(plan.plan_id()),
            Err(CheckpointError::NothingToResume {
                plan_id: plan.plan_id().to_string()
            })
        );

        assert!(matches!(transport_for(UploadTarget::Lotw), Transport::Tqsl));
        assert!(matches!(transport_for(UploadTarget::Eqsl), Transport::Eqsl));
        assert!(matches!(
            transport_for(UploadTarget::Qrz),
            Transport::AdifRequest
        ));
        assert!(matches!(
            transport_for(UploadTarget::HrdLog),
            Transport::PerQso
        ));
    }

    #[test]
    fn start_error_for_database_is_reported_for_the_service() {
        let message = start_error_message(
            Language::En,
            UploadTarget::Eqsl,
            &UploadStartError::Database,
        );
        assert!(message.contains("eQSL.cc"));
    }
}
