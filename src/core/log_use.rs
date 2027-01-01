// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kto ma otwarty dziennik (`v1.6.0`, `7C`).
//!
//! Każde otwarcie bazy z pliku zakłada blokadę współdzieloną na pliku `<baza>.inuse`. System
//! zwalnia ją razem z procesem, także po awarii, i widzi ją między Flatpakiem a zwykłą wersją,
//! których numerów procesów nie da się porównać. Kto chce podmienić plik bazy, musi dostać
//! blokadę wyłączną: nie dostanie jej, dopóki dziennik ma ktokolwiek inny.

use crate::core::crash_report::{
    lock_marker_shared, lock_session_marker, locked_file_is_at, release_session_marker,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Tyle otwierany dziennik czeka, aż inny program skończy podmianę pliku.
const SWAP_WAIT: Duration = Duration::from_secs(5);
/// Tyle podmiana czeka na program, który właśnie zamyka dziennik.
const CLOSING_WAIT: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_millis(20);

/// Dlaczego pliku dziennika nie wolno teraz otworzyć albo podmienić.
#[derive(Debug)]
pub enum LogBusy {
    /// Dziennik ma otwarty inny program.
    OpenElsewhere,
    Io(std::io::Error),
}

impl std::fmt::Display for LogBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OpenElsewhere => {
                f.write_str("the log is open in another SPLogbook instance; close it first")
            }
            Self::Io(e) => write!(f, "cannot check who has the log open: {e}"),
        }
    }
}

/// Dziennik jest otwarty: dopóki ta wartość żyje, nikt nie podmieni jego pliku.
#[derive(Debug)]
pub struct LogUse {
    db: PathBuf,
    path: PathBuf,
    file: Option<File>,
    /// Plik bazy, który otwarto.
    opened: Option<FileId>,
}

/// Plik dziennika wolno podmienić: nikt inny go nie ma i nikt go w tym czasie nie otworzy.
#[derive(Debug)]
pub struct LogAlone {
    db: PathBuf,
    path: PathBuf,
    file: Option<File>,
}

fn marker(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".inuse");
    PathBuf::from(name)
}

fn remove(file: File, path: &Path) {
    if let Err(e) = release_session_marker(file, path) {
        log::warn!("{}: {e}", path.display());
    }
}

/// Ponawia `lock`, dopóki blokadę trzyma ktoś inny, najwyżej przez `wait`.
fn lock_within(
    wait: Duration,
    mut lock: impl FnMut() -> std::io::Result<Option<File>>,
) -> std::io::Result<Option<File>> {
    let since = Instant::now();
    loop {
        match lock()? {
            None if since.elapsed() < wait => std::thread::sleep(RETRY),
            end => return Ok(end),
        }
    }
}

impl LogUse {
    /// Zgłasza otwarcie dziennika `db`. Podmiana w innym programie kończy się szybko, więc
    /// zgłoszenie na nią czeka. Katalog, w którym nie da się założyć blokady (tylko do odczytu,
    /// system plików bez blokad), nie zamyka dziennika: wynikiem jest wtedy `None`.
    pub fn begin(db: &Path) -> Result<Option<Self>, LogBusy> {
        let path = marker(db);
        match lock_within(SWAP_WAIT, || lock_marker_shared(&path)) {
            Ok(Some(file)) => Ok(Some(Self {
                db: db.to_path_buf(),
                path,
                file: Some(file),
                opened: None,
            })),
            Ok(None) => Err(LogBusy::OpenElsewhere),
            Err(e) => {
                log::warn!("{}: {e}", path.display());
                Ok(None)
            }
        }
    }

    /// Zapamiętuje plik, który właśnie otwarto.
    pub fn opened(&mut self) {
        self.opened = FileId::of(&self.db);
    }

    /// Czy pod ścieżką dziennika leży dalej ten sam plik. Starsza wersja programu podmienia go
    /// bez pytania, a zapis do odłączonego pliku przepadłby po cichu.
    #[must_use]
    pub fn is_current(&self) -> bool {
        let Some(opened) = self.opened else {
            return true;
        };
        match std::fs::metadata(&self.db) {
            Ok(_) => FileId::of(&self.db) == Some(opened),
            // Inny błąd niż brak pliku nie mówi, że plik jest inny.
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    /// Zamienia zgłoszenie na wyłączność. Gdy dziennik ma ktoś inny, zgłoszenie zostaje.
    pub fn into_alone(mut self) -> Result<LogAlone, (Self, LogBusy)> {
        self.file = None;
        let alone = lock_within(CLOSING_WAIT, || lock_session_marker(&self.path));
        let busy = match alone {
            Ok(Some(file)) => {
                return Ok(LogAlone {
                    db: self.db.clone(),
                    path: self.path.clone(),
                    file: Some(file),
                });
            }
            Ok(None) => LogBusy::OpenElsewhere,
            Err(e) => LogBusy::Io(e),
        };
        match lock_within(SWAP_WAIT, || lock_marker_shared(&self.path)) {
            Ok(file) => self.file = file,
            Err(e) => log::error!("{}: {e}", self.path.display()),
        }
        Err((self, busy))
    }
}

impl LogAlone {
    /// Wyłączność na dzienniku, którego ten program nie ma otwartego.
    pub fn begin(db: &Path) -> Result<Option<Self>, LogBusy> {
        match LogUse::begin(db)? {
            Some(using) => using.into_alone().map(Some).map_err(|(_, busy)| busy),
            None => Ok(None),
        }
    }

    /// Podmiany nie będzie: dziennik zostaje otwarty na tym samym pliku.
    #[must_use]
    pub fn into_use(self) -> Option<LogUse> {
        let db = self.db.clone();
        drop(self);
        let mut using = LogUse::begin(&db)
            .inspect_err(|e| log::error!("{}: {e}", db.display()))
            .ok()
            .flatten()?;
        using.opened();
        Some(using)
    }
}

impl Drop for LogAlone {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            remove(file, &self.path);
        }
    }
}

impl Drop for LogUse {
    /// Ostatni użytkownik usuwa plik blokady.
    fn drop(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        if file.unlock().is_ok()
            && file.try_lock().is_ok()
            && locked_file_is_at(&file, &self.path).unwrap_or_default()
        {
            remove(file, &self.path);
        }
    }
}

/// Tożsamość pliku na dysku. Windows nie pozwala podmienić otwartego pliku bazy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileId(u64, u64);

impl FileId {
    #[cfg(unix)]
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self(meta.dev(), meta.ino()))
    }

    #[cfg(not(unix))]
    fn of(_: &Path) -> Option<Self> {
        None
    }
}

#[cfg(test)]
#[path = "log_use_tests.rs"]
mod tests;
