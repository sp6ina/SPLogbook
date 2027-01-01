// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cały dziennik jednym plikiem do Club Log (`v1.6.0` #4, `4B`), tylko na polecenie operatora.
//! Serwis dopisuje QSO z pliku i niczego nie usuwa; import trwa u niego w tle, więc program pyta
//! o wynik coraz rzadziej i zawsze skończoną liczbę razy.

use crate::cloud::clublog::{Access, ClubLogError, FileState};
use crate::cloud::confirm_fetch::FetchEndpoints;
use crate::core::database::DbHandle;
use crate::core::database::upload_queue::WholeLog;
use crate::core::upload_plan::{JournalId, UploadTarget};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Ile razy program pyta o wynik importu: z odstępami poniżej to niecałe pół godziny.
const QUESTIONS: u32 = 30;

/// Po ilu nieudanych pytaniach z rzędu program przestaje pytać i mówi, co odpowiada serwis.
const FAILURES: u32 = 5;

/// Odstęp przed pytaniem numer `asked`: 5, 10, 20, 40, a potem 60 sekund. Serwis pozwala pytać
/// najwyżej co 5 sekund, a każde pytanie liczy się do limitu dobowego.
#[must_use]
pub const fn pause_before(asked: u32) -> Duration {
    let secs = match asked {
        0 => 5,
        1 => 10,
        2 => 20,
        3 => 40,
        _ => 60,
    };
    Duration::from_secs(secs)
}

/// Co wiadomo po wysłaniu pliku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSent {
    /// Ile QSO było w pliku.
    pub qsos: usize,
    pub state: FileState,
    /// QSO oznaczone jako wysłane: tylko wtedy, gdy serwis nie zgłosił żadnego błędu.
    pub marked: Vec<i64>,
    /// Ile QSO czeka na odpowiedź, jakim znakiem je zrobiono, więc nie weszło do pliku.
    pub held: usize,
}

impl FileSent {
    /// Serwis policzył wszystkie QSO z pliku i żadnego nie odrzucił.
    #[must_use]
    pub fn whole(&self) -> bool {
        matches!(self.state, FileState::Finished { faults: 0, .. }) && !self.differs()
    }

    /// Serwis skończył bez błędów, ale policzył inną liczbę QSO, niż było w pliku.
    #[must_use]
    pub fn differs(&self) -> bool {
        self.counted()
            .is_some_and(|counted| counted != self.qsos as u64)
    }

    /// Serwis ma wszystko, ale dziennik zmienił się w tym czasie, więc część QSO nie dostała
    /// znacznika.
    #[must_use]
    pub fn changed_meanwhile(&self) -> bool {
        self.whole() && self.marked.len() < self.qsos
    }

    /// Ile QSO policzył serwis, gdy skończył bez błędów.
    #[must_use]
    pub const fn counted(&self) -> Option<u64> {
        match self.state {
            FileState::Finished {
                accepted,
                duplicates,
                faults: 0,
            } => Some(accepted.saturating_add(duplicates)),
            _ => None,
        }
    }
}

/// QSO z pliku o niepewnym wyniku czekają w kolejce na decyzję, zamiast iść drugi raz.
async fn hold(db: &DbHandle, journal: JournalId, ids: Vec<i64>) -> Result<(), ClubLogError> {
    db.write(move |db| db.hold_whole_log(&journal, UploadTarget::ClubLog, &ids))
        .await
        .map(|_| ())
        .map_err(failed)
}

fn failed(error: impl std::fmt::Display) -> ClubLogError {
    ClubLogError::Failed(error.to_string())
}

/// Wysyła dziennik i czeka na wynik importu.
pub async fn send_whole_log(
    db: DbHandle,
    journal: JournalId,
    access: Access,
    endpoints: FetchEndpoints,
    stop: Arc<AtomicBool>,
    pause: fn(u32) -> Duration,
) -> Result<FileSent, ClubLogError> {
    let target = UploadTarget::ClubLog;
    let of = journal.clone();
    let WholeLog {
        adif,
        ids,
        seq,
        held,
    } = db
        .read(move |db| db.whole_log(&of, target))
        .await
        .map_err(failed)?;
    if stop.load(Ordering::SeqCst) {
        return Err(ClubLogError::Stopped);
    }
    let mut sent = FileSent {
        qsos: ids.len(),
        state: FileState::Finished {
            accepted: 0,
            duplicates: 0,
            faults: 0,
        },
        marked: Vec::new(),
        held,
    };
    if ids.is_empty() {
        return Ok(sent);
    }
    let api = endpoints.clublog(&access);
    let upload = match api.upload_file(adif).await {
        Ok(upload) => upload,
        // Serwis mógł przyjąć plik, więc te same QSO nie idą z kolejki drugi raz bez decyzji.
        Err(error @ (ClubLogError::Unsure(_) | ClubLogError::Shape)) => {
            hold(&db, journal, ids).await?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    sent.state = FileState::Waiting;
    let mut failures = 0;
    let mut problem = None;
    for asked in 0..QUESTIONS {
        tokio::time::sleep(pause(asked)).await;
        // Plik już jest w serwisie; przerwanie kończy tylko czekanie na wynik.
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match api.file_state(&upload).await {
            Ok(FileState::Waiting) => failures = 0,
            // Pytanie chwilowo się nie udało, a plik i tak został przyjęty.
            Err(ClubLogError::Failed(reason)) => {
                failures += 1;
                if failures == FAILURES {
                    problem = Some(ClubLogError::Unsure(reason));
                    break;
                }
            }
            Ok(state) => {
                sent.state = state;
                break;
            }
            Err(ClubLogError::Later(_)) => break,
            Err(ClubLogError::Refused(reason)) => {
                problem = Some(ClubLogError::Unsure(reason));
                break;
            }
            Err(error) => {
                problem = Some(error);
                break;
            }
        }
    }
    // Plik poszedł, ale nie wiadomo, które QSO są w serwisie: czekają na decyzję operatora.
    if !sent.whole() {
        hold(&db, journal, ids).await?;
        return problem.map_or(Ok(sent), Err);
    }
    let now = crate::cloud::scheduler::now_unix();
    let (of, all) = (journal.clone(), ids.clone());
    sent.marked = db
        .write(move |db| db.mark_whole_log(&of, target, &all, seq, now))
        .await
        .map_err(failed)?;
    if sent.marked.is_empty() {
        // Zmiana zbiorcza nie mówi, których QSO dotyczyła.
        hold(&db, journal, ids).await?;
    }
    Ok(sent)
}

#[cfg(test)]
#[path = "clublog_file_tests.rs"]
mod tests;
