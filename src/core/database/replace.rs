// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zamiana pliku dziennika na kopię zapasową bez utraty QSO (`v1.6.0`, `7B`).

use super::handle::DB_SWAP_DRAIN_TIMEOUT;
use super::{DbError, DbHandle, Journal, LogDatabase, SwapGuard};
use crate::core::backup::{BackupError, BackupManager, RestoreOutcome};
use crate::core::log_use::LogAlone;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Dzienniki podmienionej bazy albo błąd ich odczytu.
pub type SwappedJournals = rusqlite::Result<Vec<Journal>>;

/// Dlaczego zamiana się nie udała.
#[derive(Debug)]
pub enum ReplaceError {
    Backup(BackupError),
    Db(DbError),
    Sqlite(rusqlite::Error),
    /// Plik po zamianie nie dał się otworzyć.
    Reopen(String),
    /// Wątek skończył bez wyniku.
    Stopped,
}

impl std::fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backup(e) => write!(f, "{e}"),
            Self::Db(e) => write!(f, "{e}"),
            Self::Sqlite(e) => write!(f, "{e}"),
            Self::Reopen(detail) => write!(f, "{detail}"),
            Self::Stopped => write!(f, "the worker stopped"),
        }
    }
}

impl std::error::Error for ReplaceError {}

/// Wynik zamiany. Baza, która stoi, czeka na decyzję wywołującego w `guard`.
pub enum Replaced {
    /// Plik i połączenie bez zmian.
    Kept {
        error: ReplaceError,
        guard: Option<SwapGuard>,
    },
    Done {
        /// Dzienniki sprzed zamiany; `None`, gdy baza nie była plikiem.
        before: Option<Vec<Journal>>,
        /// Błąd: podmiana wycofana, w pliku jest poprzednia baza.
        committed: Result<RestoreOutcome, BackupError>,
        /// Błąd: pliku nie da się otworzyć, a zapisy odrzuca baza zastępcza.
        reopened: Result<SwappedJournals, ReplaceError>,
        guard: SwapGuard,
    },
}

fn lock(slot: &Mutex<LogDatabase>) -> MutexGuard<'_, LogDatabase> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Przywraca `backup` w miejsce `db_path`. Może trwać długo, więc wołający ma własny wątek.
///
/// Zapisy stają, zanim powstanie kopia bieżącej bazy: QSO przyjęte wcześniej jest w tej kopii, a
/// późniejsze dostaje odmowę, więc jego nadawca wie, że go tu nie ma. Połączenie piszące
/// zastępuje na ten czas baza tylko do odczytu, więc zapis z pominięciem [`DbHandle`] też nie
/// przepada po cichu.
pub fn replace_log<E: std::fmt::Display>(
    db: &DbHandle,
    backup: &Path,
    db_path: &Path,
    backup_dir: &Path,
    reopen: impl FnOnce(&Path) -> Result<LogDatabase, E>,
) -> Replaced {
    let kept = |error, guard| Replaced::Kept { error, guard };
    let prepared = match BackupManager::prepare_restore(backup, db_path) {
        Ok(prepared) => prepared,
        Err(e) => return kept(ReplaceError::Backup(e), None),
    };
    let guard = match db.suspend_for_file_swap(DB_SWAP_DRAIN_TIMEOUT) {
        Ok(guard) => guard,
        Err(e) => return kept(ReplaceError::Db(e), None),
    };
    let slot = db.legacy_writer();
    let mut placeholder = match LogDatabase::closed_placeholder() {
        Ok(placeholder) => placeholder,
        Err(e) => return kept(ReplaceError::Sqlite(e), Some(guard)),
    };
    placeholder.attach_delta_hub(db.delta_hub());
    let mut log = std::mem::replace(&mut *lock(slot), placeholder);
    // Do końca podmiany nikt inny nie otworzy dziennika, więc żaden program nie dopisze QSO po
    // zrobieniu kopii ani do pliku, którego już nie ma.
    let alone = match log.file_path() {
        Some(_) => log.exclude_others(),
        None => LogAlone::begin(db_path),
    };
    let alone = match alone {
        Ok(alone) => alone,
        Err(busy) => {
            *lock(slot) = log;
            let refused = BackupError::Restore(format!("Restore refused: {busy}"));
            return kept(ReplaceError::Backup(refused), Some(guard));
        }
    };
    let previous = match BackupManager::save_before_restore(db_path, backup_dir) {
        Ok(previous) => previous,
        Err(e) => {
            if log.file_path().is_some() {
                log.share_again(alone);
            }
            *lock(slot) = log;
            return kept(ReplaceError::Backup(e), Some(guard));
        }
    };
    let before = log.file_path().and_then(|_| log.get_all_journals().ok());
    drop(log);
    let committed = prepared.commit(&previous);
    drop(alone);
    // Brak pliku jest błędem (B-05), zanim `reopen` dostanie ścieżkę.
    let reopened = LogDatabase::require_existing_file(db_path)
        .map_err(|e| ReplaceError::Reopen(e.to_string()))
        .and_then(|()| reopen(db_path).map_err(|e| ReplaceError::Reopen(e.to_string())))
        .and_then(|file_db| {
            // Po zrobieniu kopii QSO mogło już wyjść: serwisy bez kontroli duplikatów czekają.
            // Kolejka bez tego oznaczenia nie może ruszyć.
            if committed.is_ok() {
                file_db
                    .distrust_restored_queue()
                    .map_err(|e| ReplaceError::Reopen(format!("upload queue: {e}")))?;
            }
            Ok(file_db)
        })
        .map(|mut file_db| {
            file_db.attach_delta_hub(db.delta_hub());
            let journals = file_db.get_all_journals();
            *lock(slot) = file_db;
            journals
        });
    Replaced::Done {
        before,
        committed,
        reopened,
        guard,
    }
}
