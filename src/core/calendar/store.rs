// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kopie plików kalendarza w katalogu danych i zadanie, które je czyta poza ekranem.

use super::ics::{self, Calendar, IcsError, MAX_FILE_BYTES};
use super::{Changes, Entry, Reminders, entries};
use crate::core::feed::write_durable;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

pub const MAX_FILES: usize = 20;
/// Po tylu dniach plik jest oznaczony jako dawno nieodświeżony.
const STALE_SECS: i64 = 30 * 86_400;
const INDEX: &str = "calendars.json";

/// Wczytany plik. Adres źródłowy nie jest zapisywany, tylko sama nazwa pliku.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Numer kopii: `calendar-<number>.ics`.
    pub number: u32,
    /// Nazwa z pliku albo nazwa pliku.
    pub name: String,
    pub product: String,
    /// Kiedy powstał plik operatora, a bez tej daty: kiedy został wczytany.
    pub dated: i64,
}

impl FileInfo {
    #[must_use]
    pub fn is_stale(&self, now: i64) -> bool {
        now - self.dated > STALE_SECS
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Index {
    files: Vec<FileInfo>,
    reminders: Reminders,
}

/// Plik na liście okna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedFile {
    pub info: FileInfo,
    pub events: usize,
    pub skipped: usize,
    /// Kopii nie da się odczytać.
    pub error: Option<IcsError>,
}

/// Wynik polecenia operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Added {
        name: String,
        events: usize,
    },
    /// Ten sam kalendarz wczytany ponownie.
    Replaced {
        name: String,
        changes: Changes,
    },
    TooManyFiles,
    Failed {
        file: String,
        error: IcsError,
    },
}

/// Gotowe dane okna.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub files: Vec<ListedFile>,
    pub entries: Arc<Vec<Entry>>,
    /// Tylko po starcie: zapisane przypomnienia.
    pub reminders: Option<Reminders>,
    pub outcome: Option<Outcome>,
}

#[derive(Debug)]
pub enum Command {
    Add {
        path: PathBuf,
        now: i64,
    },
    Remove {
        number: u32,
        now: i64,
    },
    /// Nowy dzień: inne terminy powtórzeń, zakończone znikają.
    Refresh {
        now: i64,
    },
    Reminders(Reminders),
}

struct Loaded {
    info: FileInfo,
    calendar: Result<Calendar, IcsError>,
}

struct Store {
    dir: PathBuf,
    files: Vec<Loaded>,
    reminders: Reminders,
}

fn read_limited(path: &Path) -> Result<Vec<u8>, IcsError> {
    let file = std::fs::File::open(path).map_err(|_| IcsError::Io)?;
    let mut body = Vec::new();
    let limit = MAX_FILE_BYTES as u64 + 1;
    file.take(limit)
        .read_to_end(&mut body)
        .map_err(|_| IcsError::Io)?;
    Ok(body)
}

/// Kopie bez spisu: nazwy są w samych plikach.
fn copies(dir: &Path) -> Vec<FileInfo> {
    let copy = |number: u32| {
        let path = dir.join(format!("calendar-{number}.ics"));
        let calendar = read_limited(&path)
            .and_then(|body| ics::parse(&body))
            .ok()?;
        let modified = std::fs::metadata(&path).and_then(|meta| meta.modified());
        let dated = modified
            .ok()
            .and_then(|at| jiff::Timestamp::try_from(at).ok());
        Some(FileInfo {
            number,
            name: calendar.name,
            product: calendar.product,
            dated: dated.map_or(0, jiff::Timestamp::as_second),
        })
    };
    (1..=u32::try_from(MAX_FILES).unwrap_or(0))
        .filter_map(copy)
        .collect()
}

impl Store {
    fn open(dir: PathBuf) -> Self {
        let index = match std::fs::read(dir.join(INDEX)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("The list of calendars is unreadable, rebuilding it: {e}");
                Index {
                    files: copies(&dir),
                    ..Index::default()
                }
            }),
            Err(_) => Index::default(),
        };
        let mut store = Self {
            dir,
            files: Vec::new(),
            reminders: index.reminders,
        };
        for info in index.files.into_iter().take(MAX_FILES) {
            let calendar = read_limited(&store.copy_path(info.number)).and_then(|b| ics::parse(&b));
            store.files.push(Loaded { info, calendar });
        }
        store
    }

    fn copy_path(&self, number: u32) -> PathBuf {
        self.dir.join(format!("calendar-{number}.ics"))
    }

    fn save(&self) -> Result<(), IcsError> {
        let index = Index {
            files: self.files.iter().map(|file| file.info.clone()).collect(),
            reminders: self.reminders.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&index).map_err(|_| IcsError::Io)?;
        std::fs::create_dir_all(&self.dir).map_err(|_| IcsError::Io)?;
        write_durable(&self.dir.join(INDEX), &bytes).map_err(|_| IcsError::Io)
    }

    /// Wczytuje plik. Kalendarz o tej samej nazwie i programie zastępuje poprzedni; błąd
    /// zostawia poprzedni bez zmian.
    fn add(&mut self, path: &Path, now: i64) -> Outcome {
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match self.replace(path, &file, now) {
            Ok(outcome) => outcome,
            Err(error) => {
                log::warn!("Calendar file not read: {error:?}");
                Outcome::Failed { file, error }
            }
        }
    }

    fn replace(&mut self, path: &Path, file: &str, now: i64) -> Result<Outcome, IcsError> {
        let body = read_limited(path)?;
        let calendar = ics::parse(&body)?;
        let modified = std::fs::metadata(path).and_then(|meta| meta.modified());
        let dated = modified
            .ok()
            .and_then(|time| jiff::Timestamp::try_from(time).ok())
            .map_or(now, |time| time.as_second().min(now));
        let name = if calendar.name.is_empty() {
            file.to_string()
        } else {
            calendar.name.clone()
        };
        let known = (self.files.iter())
            .position(|f| f.info.name == name && f.info.product == calendar.product);
        if known.is_none() && self.files.len() >= MAX_FILES {
            return Ok(Outcome::TooManyFiles);
        }
        let number = match known {
            Some(at) => self.files[at].info.number,
            None => (1..=u32::try_from(MAX_FILES).unwrap_or(u32::MAX))
                .find(|n| self.files.iter().all(|f| f.info.number != *n))
                .ok_or(IcsError::Io)?,
        };
        std::fs::create_dir_all(&self.dir).map_err(|_| IcsError::Io)?;
        write_durable(&self.copy_path(number), &body).map_err(|_| IcsError::Io)?;
        let events = calendar.events.len();
        let info = FileInfo {
            number,
            name: name.clone(),
            product: calendar.product.clone(),
            dated,
        };
        let outcome = if let Some(at) = known {
            let changes = match &self.files[at].calendar {
                Ok(old) => Changes::between(old, &calendar, now),
                Err(_) => Changes::default(),
            };
            let calendar = Ok(calendar);
            self.files[at] = Loaded { info, calendar };
            Outcome::Replaced { name, changes }
        } else {
            let calendar = Ok(calendar);
            self.files.push(Loaded { info, calendar });
            Outcome::Added { name, events }
        };
        self.save()?;
        Ok(outcome)
    }

    fn remove(&mut self, number: u32) {
        self.files.retain(|file| file.info.number != number);
        if let Err(e) = std::fs::remove_file(self.copy_path(number)) {
            log::warn!("The calendar copy was not removed: {e}");
        }
        self.save_or_warn();
    }

    fn save_or_warn(&self) {
        if self.save().is_err() {
            log::warn!("The list of calendars was not saved");
        }
    }

    fn snapshot(&self, now: i64, outcome: Option<Outcome>) -> Snapshot {
        let files = self.files.iter().map(|file| ListedFile {
            info: file.info.clone(),
            events: file.calendar.as_ref().map_or(0, |c| c.events.len()),
            skipped: file.calendar.as_ref().map_or(0, |c| c.skipped),
            error: file.calendar.as_ref().err().copied(),
        });
        let calendars = self
            .files
            .iter()
            .filter_map(|file| Some((file.info.number, file.calendar.as_ref().ok()?)));
        Snapshot {
            files: files.collect(),
            entries: Arc::new(entries(calendars, now)),
            reminders: None,
            outcome,
        }
    }
}

/// Wątek, który czyta i zapisuje pliki; kończy się po upuszczeniu uchwytu.
#[derive(Debug)]
pub struct CalendarWorker {
    commands: mpsc::Sender<Command>,
    snapshots: mpsc::Receiver<Snapshot>,
}

impl CalendarWorker {
    pub fn spawn(dir: PathBuf, now: i64, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, inbox) = mpsc::channel();
        let (publish, snapshots) = mpsc::channel();
        std::thread::spawn(move || {
            let mut store = Store::open(dir);
            if store.reminders.forget_past(now) {
                store.save_or_warn();
            }
            let mut snapshot = store.snapshot(now, None);
            snapshot.reminders = Some(store.reminders.clone());
            let mut next = Some(snapshot);
            loop {
                if let Some(snapshot) = next.take() {
                    if publish.send(snapshot).is_err() {
                        return;
                    }
                    wake();
                }
                let Ok(command) = inbox.recv() else {
                    return;
                };
                next = match command {
                    Command::Add { path, now } => {
                        let outcome = store.add(&path, now);
                        Some(store.snapshot(now, Some(outcome)))
                    }
                    Command::Remove { number, now } => {
                        store.remove(number);
                        Some(store.snapshot(now, None))
                    }
                    Command::Refresh { now } => Some(store.snapshot(now, None)),
                    Command::Reminders(reminders) => {
                        store.reminders = reminders;
                        store.save_or_warn();
                        None
                    }
                };
            }
        });
        Self {
            commands,
            snapshots,
        }
    }

    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            log::warn!("The calendar task has stopped");
        }
    }

    pub fn drain(&self) -> impl Iterator<Item = Snapshot> + '_ {
        self.snapshots.try_iter()
    }

    #[cfg(test)]
    pub(crate) fn wait(&self) -> Snapshot {
        let limit = std::time::Duration::from_secs(20);
        self.snapshots.recv_timeout(limit).unwrap()
    }
}
