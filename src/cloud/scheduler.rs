// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zegar wysyłki i kolejka sprzed `v1.6.0` #4 (`4B`), trzymana w pliku `upload_queue.json`.
//!
//! Plik jest czytany raz: QSO przechodzą do kolejki w bazie, a plik dostaje nazwę
//! `upload_queue.json.imported`. Uszkodzony plik zostaje na miejscu i jest zgłoszony. Program
//! nigdy go nie kasuje i nigdy do niego nie zapisuje.

use crate::core::database::upload_queue::{OldItem, OldState};
use crate::core::upload_plan::UploadTarget;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Aktualny czas uniksowy w sekundach (używany przez warstwę I/O).
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Największy plik starej kolejki, który program wczyta.
const OLD_QUEUE_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct OldQueue {
    jobs: Vec<OldJob>,
}

#[derive(Deserialize)]
struct OldJob {
    service: String,
    adif: String,
    status: String,
}

/// Dlaczego starej kolejki nie da się przenieść.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OldQueueError {
    Read(String),
    /// Treść nie jest kolejką tego programu.
    Damaged(String),
}

impl std::fmt::Display for OldQueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(detail) | Self::Damaged(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for OldQueueError {}

/// Ścieżka pliku starej kolejki (APPDATA/SPLogbook na Windows, XDG_DATA_HOME lub
/// ~/.local/share/splogbook na innych systemach).
#[must_use]
pub fn old_queue_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.is_empty()
        {
            return PathBuf::from(appdata)
                .join("SPLogbook")
                .join("upload_queue.json");
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg) = crate::core::xdg::XdgPaths::resolve() {
            return xdg.data_home.join("upload_queue.json");
        }
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("splogbook")
            .join("upload_queue.json");
    }
    PathBuf::from("upload_queue.json")
}

/// Czyta starą kolejkę; `None`, gdy pliku nie ma. Niczego nie zmienia.
pub fn read_old_queue(path: &Path) -> Result<Option<Vec<OldItem>>, OldQueueError> {
    let size = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(OldQueueError::Read(error.to_string())),
    };
    if size > OLD_QUEUE_LIMIT {
        return Err(OldQueueError::Damaged(format!("{size} B")));
    }
    let text = std::fs::read(path).map_err(|error| OldQueueError::Read(error.to_string()))?;
    let queue: OldQueue =
        serde_json::from_slice(&text).map_err(|error| OldQueueError::Damaged(error.to_string()))?;
    let mut items = Vec::new();
    for job in queue.jobs {
        let target = match job.service.as_str() {
            "ClubLog" => UploadTarget::ClubLog,
            "Qrz" => UploadTarget::Qrz,
            "Eqsl" => UploadTarget::Eqsl,
            other => return Err(OldQueueError::Damaged(other.to_string())),
        };
        let state = match job.status.as_str() {
            "Done" => OldState::Sent,
            "Pending" => OldState::Waiting,
            _ => OldState::Uncertain,
        };
        for qso in crate::core::adif::parse_adif(&job.adif) {
            items.push(OldItem { target, state, qso });
        }
    }
    Ok(Some(items))
}

/// Odkłada przeniesiony plik pod nową nazwą, bez nadpisywania wcześniejszego.
pub fn retire_old_queue(path: &Path) -> std::io::Result<PathBuf> {
    let named = |suffix: String| {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(suffix);
        path.with_file_name(name)
    };
    let mut kept = named(".imported".to_string());
    let mut n = 1;
    while kept.exists() {
        n += 1;
        kept = named(format!(".imported{n}"));
    }
    std::fs::rename(path, &kept)?;
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plik w postaci, jaką zapisywał program do `v1.6.0` #4A.
    fn old_file(jobs: &[(&str, &str, &str)]) -> String {
        let jobs: Vec<_> = jobs
            .iter()
            .enumerate()
            .map(|(id, (service, status, adif))| {
                serde_json::json!({
                    "id": id, "service": service, "adif": adif, "attempts": 1,
                    "status": status, "last_error": null, "created_at": 5, "next_attempt_at": 5
                })
            })
            .collect();
        serde_json::json!({
            "jobs": jobs, "next_id": 9, "last_attempt_at": {"Qrz": 5}, "max_attempts": 5,
            "base_backoff_secs": 30, "max_backoff_secs": 3600
        })
        .to_string()
    }

    #[test]
    fn v160_4b_the_old_queue_file_is_read_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("upload_queue.json");
        assert_eq!(read_old_queue(&path), Ok(None));
        let adif = "<CALL:6>SP6AAA<QSO_DATE:8>20261225<TIME_ON:4>1200<BAND:3>20m<MODE:2>CW<EOR>";
        let jobs = [
            ("ClubLog", "Pending", adif),
            ("Qrz", "InFlight", adif),
            ("Eqsl", "Failed", adif),
            ("Qrz", "Done", adif),
        ];
        std::fs::write(&path, old_file(&jobs)).unwrap();
        let items = read_old_queue(&path).unwrap().unwrap();
        let states: Vec<_> = items.iter().map(|item| (item.target, item.state)).collect();
        assert_eq!(
            states,
            [
                (UploadTarget::ClubLog, OldState::Waiting),
                (UploadTarget::Qrz, OldState::Uncertain),
                (UploadTarget::Eqsl, OldState::Uncertain),
                (UploadTarget::Qrz, OldState::Sent),
            ]
        );
        assert_eq!(items[0].qso.callsign, "SP6AAA");
        let kept = retire_old_queue(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(kept).unwrap(), old_file(&jobs));
        std::fs::write(&path, "x").unwrap();
        retire_old_queue(&path).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// Błąd G: uszkodzony plik nie jest pustą kolejką.
    #[test]
    fn v160_4b_a_damaged_queue_file_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("upload_queue.json");
        let good = old_file(&[("Qrz", "Pending", "<CALL:6>SP6AAA<EOR>")]);
        for text in ["", "{", &good[..good.len() / 2], "[]", "\u{0}\u{0}"] {
            std::fs::write(&path, text).unwrap();
            assert!(
                matches!(read_old_queue(&path), Err(OldQueueError::Damaged(_))),
                "{text:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
