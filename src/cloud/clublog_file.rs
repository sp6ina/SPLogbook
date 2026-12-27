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
    let upload = api.upload_file(adif).await?;
    sent.state = FileState::Waiting;
    for asked in 0..QUESTIONS {
        tokio::time::sleep(pause(asked)).await;
        // Plik już jest w serwisie; przerwanie kończy tylko czekanie na wynik.
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match api.file_state(&upload).await {
            // Plik czeka albo pytanie chwilowo się nie udało: plik i tak został przyjęty.
            Ok(FileState::Waiting) | Err(ClubLogError::Failed(_)) => {}
            Ok(state) => {
                sent.state = state;
                break;
            }
            Err(ClubLogError::Later(_)) => break,
            Err(error) => return Err(error),
        }
    }
    if let FileState::Finished { faults: 0, .. } = sent.state {
        let now = crate::cloud::scheduler::now_unix();
        sent.marked = db
            .write(move |db| db.mark_whole_log(&journal, target, &ids, seq, now))
            .await
            .map_err(failed)?;
    }
    Ok(sent)
}

#[cfg(test)]
#[path = "clublog_file_tests.rs"]
mod tests;
