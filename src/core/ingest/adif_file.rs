// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Import pliku ADIF poza wątkiem okna (`F-MED-24`): odczyt, parsowanie i zapis porcjami, z
//! postępem, przerwaniem i śladem na dysku, gdy program zamknięto w trakcie.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use super::{ImportEnd, ImportOptions, ImportReport, IngestError, QsoIngestor};
use crate::core::adif::{AdifEngine, AdifError, AdifParseMode, MAX_ADIF_FILE_SIZE};
use crate::core::database::ChangeOrigin;
use crate::core::qso::QsoRecord;

/// Skąd wziąć treść.
#[derive(Debug, Clone)]
pub enum AdifSource {
    File(PathBuf),
    /// Gotowy tekst i nazwa źródła do komunikatu.
    Text {
        name: String,
        content: String,
    },
    /// QSO już odczytane z serwisu, zaakceptowane przez operatora.
    Records {
        name: String,
        qsos: Vec<QsoRecord>,
    },
}

impl AdifSource {
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Text { name, .. } | Self::Records { name, .. } => name.clone(),
        }
    }
}

/// Zlecenie importu; dziennik jest ustalony w chwili kliknięcia.
#[derive(Debug, Clone)]
pub struct AdifImportJob {
    pub source: AdifSource,
    pub journal_id: String,
    pub journal_name: String,
    /// Plik śladu przerwanego importu; `None` = bez śladu (baza tylko w pamięci).
    pub marker: Option<PathBuf>,
}

/// Postęp i przerwanie, wspólne dla wątku importu i okna.
#[derive(Debug, Default)]
pub struct ImportControl {
    cancel: AtomicBool,
    /// Program się zamyka: ślad na dysku zostaje do następnego uruchomienia.
    closing: AtomicBool,
    read: AtomicUsize,
    read_percent: AtomicUsize,
    stored: AtomicUsize,
    /// Zero, dopóki trwa odczyt.
    total: AtomicUsize,
}

/// Etap importu do pokazania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStage {
    Reading { records: usize, percent: usize },
    Storing { stored: usize, total: usize },
}

impl ImportControl {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn close(&self) {
        self.closing.store(true, Ordering::Release);
        self.cancel();
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn stage(&self) -> ImportStage {
        let total = self.total.load(Ordering::Acquire);
        if total == 0 {
            ImportStage::Reading {
                records: self.read.load(Ordering::Relaxed),
                percent: self.read_percent.load(Ordering::Relaxed),
            }
        } else {
            ImportStage::Storing {
                stored: self.stored.load(Ordering::Relaxed),
                total,
            }
        }
    }
}

/// Dlaczego import się skończył.
#[derive(Debug)]
pub enum AdifImportEnd {
    Done,
    Cancelled,
    /// Pliku nie dało się odczytać; nic nie zapisano.
    Unreadable(std::io::Error),
    /// Treść przekracza limity importu; nic nie zapisano.
    Invalid(AdifError),
    /// Błąd bazy; `report.inserted` mówi, ile QSO już jest w dzienniku.
    Failed(IngestError),
}

#[derive(Debug)]
pub struct AdifImportOutcome {
    pub source: String,
    pub journal_id: String,
    pub journal_name: String,
    pub end: AdifImportEnd,
    pub report: ImportReport,
    /// Ile QSO miało zostać zapisanych.
    pub total: usize,
    /// Rekordy uszkodzone w pliku.
    pub damaged: usize,
    /// Niepełne pary `SIG`/`SIG_INFO`; ich wartości są w polach dodatkowych QSO.
    pub notices: usize,
    pub first_error: Option<String>,
}

/// Ślad importu przerwanego przez zamknięcie programu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportMarker {
    pub source: String,
    pub journal: String,
    /// Pusty w śladzie sprzed `7B`: znana jest wtedy tylko nazwa dziennika.
    pub journal_id: String,
    /// Plik, z którego można dokończyć import.
    pub file: Option<PathBuf>,
    pub stored: usize,
    pub total: usize,
}

impl ImportMarker {
    /// Ślad z poprzedniego uruchomienia. Nieczytelny plik też jest śladem, tylko bez szczegółów.
    #[must_use]
    pub fn load(path: &Path) -> Option<Self> {
        match std::fs::read(path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("import marker {}: {e}", path.display());
                Self::default()
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                log::warn!("import marker {}: {e}", path.display());
                None
            }
        }
    }

    pub fn remove(path: &Path) {
        if let Err(e) = std::fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("import marker {}: {e}", path.display());
        }
    }

    fn save(&self, path: &Path) {
        let temporary = path.with_extension("tmp");
        let saved = serde_json::to_vec(self)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&temporary, bytes))
            .and_then(|()| std::fs::rename(&temporary, path));
        if let Err(e) = saved {
            log::warn!("import marker {}: {e}", path.display());
        }
    }
}

/// Czyta plik po kawałku: nie więcej niż limit importu i tylko do przerwania przez operatora.
fn read_file(path: &Path, control: &ImportControl) -> Result<Vec<u8>, AdifImportEnd> {
    const STEP: u64 = 1024 * 1024;
    let mut file = std::fs::File::open(path).map_err(AdifImportEnd::Unreadable)?;
    let mut bytes = Vec::new();
    loop {
        if control.is_cancelled() {
            return Err(AdifImportEnd::Cancelled);
        }
        let read = file.by_ref().take(STEP).read_to_end(&mut bytes);
        if read.map_err(AdifImportEnd::Unreadable)? == 0 {
            return Ok(bytes);
        }
        if bytes.len() > MAX_ADIF_FILE_SIZE {
            return Err(AdifImportEnd::Invalid(AdifError::TooLarge));
        }
    }
}

/// Wykonuje cały import w wątku wywołującego.
#[must_use]
pub fn run(
    ingestor: &QsoIngestor,
    job: AdifImportJob,
    control: &ImportControl,
) -> AdifImportOutcome {
    let source = job.source.name();
    let mut outcome = AdifImportOutcome {
        source,
        journal_id: job.journal_id.clone(),
        journal_name: job.journal_name.clone(),
        end: AdifImportEnd::Cancelled,
        report: ImportReport::default(),
        total: 0,
        damaged: 0,
        notices: 0,
        first_error: None,
    };
    let marker = job.marker.as_deref();
    let mut file = None;
    let content = match job.source {
        AdifSource::Records { qsos, .. } => {
            return store(ingestor, qsos, outcome, marker, None, control);
        }
        AdifSource::Text { content, .. } => content,
        AdifSource::File(path) => match read_file(&path, control) {
            Ok(bytes) => {
                file = Some(path);
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Err(end) => {
                outcome.end = end;
                return outcome;
            }
        },
    };
    let parsed = AdifEngine::parse_reader_with_progress(
        content.as_bytes(),
        AdifParseMode::Compatibility,
        &mut |progress| {
            control.read.store(progress.records, Ordering::Relaxed);
            let percent = progress.bytes * 100 / progress.total_bytes.max(1);
            control.read_percent.store(percent, Ordering::Relaxed);
            !control.is_cancelled()
        },
    );
    drop(content);
    if control.is_cancelled() {
        return outcome;
    }
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(e) => {
            outcome.end = AdifImportEnd::Invalid(e);
            return outcome;
        }
    };
    outcome.damaged = parsed.rejected;
    let incomplete = parsed.reference_notices.iter().filter(|n| n.incomplete);
    outcome.notices = incomplete.count();
    outcome.first_error = parsed.errors.into_iter().next();
    store(ingestor, parsed.qsos, outcome, marker, file, control)
}

/// Zapisuje odczytane QSO porcjami, ze śladem na dysku.
fn store(
    ingestor: &QsoIngestor,
    qsos: Vec<QsoRecord>,
    mut outcome: AdifImportOutcome,
    marker_path: Option<&Path>,
    file: Option<PathBuf>,
    control: &ImportControl,
) -> AdifImportOutcome {
    let options = ImportOptions {
        origin: ChangeOrigin::Import,
        journal_id: outcome.journal_id.clone(),
        enrich: true,
        keep_probable_duplicates: false,
    };
    let mut marker = ImportMarker {
        source: outcome.source.clone(),
        journal: outcome.journal_name.clone(),
        journal_id: outcome.journal_id.clone(),
        file,
        stored: 0,
        total: 0,
    };
    let cancelled = || control.is_cancelled();
    let result = ingestor.import_until(qsos, &options, &cancelled, &mut |stored, total| {
        control.stored.store(stored, Ordering::Relaxed);
        control.total.store(total, Ordering::Release);
        if let Some(path) = marker_path {
            marker.stored = stored;
            marker.total = total;
            marker.save(path);
        }
        !control.is_cancelled()
    });
    outcome.report = result.report;
    outcome.total = result.total;
    outcome.end = match result.end {
        ImportEnd::Done => AdifImportEnd::Done,
        ImportEnd::Cancelled => AdifImportEnd::Cancelled,
        ImportEnd::Failed(e) => AdifImportEnd::Failed(e),
    };
    let unfinished = !matches!(outcome.end, AdifImportEnd::Done);
    if let Some(path) = marker_path
        && !(unfinished && control.closing.load(Ordering::Acquire))
    {
        ImportMarker::remove(path);
    }
    outcome
}

#[cfg(test)]
#[path = "adif_file_tests.rs"]
mod tests;
