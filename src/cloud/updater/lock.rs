// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Atomowa blokada współbieżności aktualizatora SPLogbook (M3-A)

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::cloud::updater::UpdaterError;
use crate::cloud::updater::attempt_id::UpdateAttemptId;

/// Nazwa kanonicznego pliku blokady współbieżności aktualizacji.
pub const UPDATE_LOCK_FILENAME: &str = ".update.lock";

/// Wersja schematu rekordu blokady aktualizatora.
pub const UPDATE_LOCK_RECORD_VERSION: u32 = 1;

/// Po tym czasie porzucona blokada (np. po awarii procesu) może zostać odzyskana.
pub const STALE_LOCK_AGE_SECS: i64 = 600;

/// Rekord tożsamości właściciela blokady zapisywany w pliku `.update.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateLockRecord {
    pub record_version: u32,
    pub attempt_id: UpdateAttemptId,
    pub pid: u32,
    pub process_start_identity: Option<String>,
    pub installation_identity: String,
    pub creation_time: Timestamp,
    pub sanitized_executable_identity: String,
}

impl UpdateLockRecord {
    pub fn new(attempt_id: UpdateAttemptId, installation_identity: String) -> Self {
        let exe_name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "SPLogbook".into());

        Self {
            record_version: UPDATE_LOCK_RECORD_VERSION,
            attempt_id,
            pid: std::process::id(),
            process_start_identity: None,
            installation_identity,
            creation_time: Timestamp::now(),
            sanitized_executable_identity: exe_name,
        }
    }
}

/// Plik, którego blokada systemowa dopuszcza jedno odzyskiwanie naraz.
const RECOVERY_FILENAME: &str = ".update.lock.recovery";

/// Tworzy plik blokady tylko wtedy, gdy go nie ma (`O_EXCL` / `CREATE_NEW`).
fn create_lock_file(lock_path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lock_path)
}

fn cannot_create(lock_path: &Path, e: &std::io::Error) -> UpdaterError {
    UpdaterError::Io(format!(
        "Nie można utworzyć pliku blokady {}: {e}",
        lock_path.display()
    ))
}

fn busy(lock_path: &Path) -> UpdaterError {
    UpdaterError::LockContended(format!(
        "Plik blokady {} jest zablokowany przez inny proces",
        lock_path.display()
    ))
}

fn contended(owner: &UpdateLockRecord) -> UpdaterError {
    UpdaterError::LockContended(format!(
        "Inna aktualizacja jest aktywna (PID {}, próba {}, rozpoczęta {})",
        owner.pid, owner.attempt_id, owner.creation_time
    ))
}

fn is_abandoned(owner: &UpdateLockRecord) -> bool {
    let age = Timestamp::now().as_second() - owner.creation_time.as_second();
    age > STALE_LOCK_AGE_SECS
}

fn parse_owner(bytes: &[u8]) -> Option<UpdateLockRecord> {
    serde_json::from_slice(bytes).ok()
}

/// Rekord z istniejącego pliku blokady. Inna próba może właśnie go zapisywać, stąd kilka
/// odczytów.
fn read_owner(lock_path: &Path) -> Result<UpdateLockRecord, UpdaterError> {
    const READS: u32 = 6;
    let mut bytes = None;
    for read in 1..=READS {
        bytes = fs::read(lock_path).ok();
        if let Some(owner) = bytes.as_deref().and_then(parse_owner) {
            return Ok(owner);
        }
        if read < READS {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    match bytes {
        Some(bytes) if !bytes.is_empty() => Err(UpdaterError::LockCorrupt(format!(
            "Plik blokady {} istnieje, lecz zawiera uszkodzone dane",
            lock_path.display()
        ))),
        _ => Err(busy(lock_path)),
    }
}

/// Usuwa porzuconą blokadę `seen` (`F-LOW-09`). `Ok(false)`: w międzyczasie odzyskał ją ktoś
/// inny, a jego świeża blokada zostaje nietknięta.
///
/// Dwie niezależne ochrony: odzyskuje tylko jeden proces naraz, a plik jest najpierw
/// przenoszony pod własną nazwę i kasowany dopiero wtedy, gdy to nadal ta sama próba.
fn remove_abandoned(
    installation_root: &Path,
    lock_path: &Path,
    seen: &UpdateLockRecord,
) -> Result<bool, UpdaterError> {
    let io = |e: std::io::Error| {
        UpdaterError::Io(format!(
            "Nie można odzyskać pliku blokady {}: {e}",
            lock_path.display()
        ))
    };
    let recovery_path = installation_root.join(RECOVERY_FILENAME);
    let recovery = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&recovery_path)
        .map_err(io)?;
    if recovery.try_lock().is_err() {
        return Ok(false);
    }
    let removed = take_and_remove(lock_path, seen);
    // Nazwa znika przed zwolnieniem blokady; gdy system na to nie pozwala, pusty plik zostaje.
    let _ = fs::remove_file(&recovery_path);
    drop(recovery);
    removed.map_err(io)
}

fn take_and_remove(lock_path: &Path, seen: &UpdateLockRecord) -> std::io::Result<bool> {
    let still_there = |path: &Path| -> std::io::Result<bool> {
        Ok(parse_owner(&fs::read(path)?).is_some_and(|now| now.attempt_id == seen.attempt_id))
    };
    match still_there(lock_path) {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    }
    let taken = lock_path.with_extension(format!("lock.{}", UpdateAttemptId::generate()));
    match fs::rename(lock_path, &taken) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    }
    if still_there(&taken)? {
        log::warn!(
            "Odzyskiwanie porzuconej blokady aktualizacji (PID {}, rozpoczęta {})",
            seen.pid,
            seen.creation_time
        );
        fs::remove_file(&taken)?;
        return Ok(true);
    }
    // To już cudza, świeża blokada: wraca na miejsce, o ile nikt nie założył następnej.
    if fs::hard_link(&taken, lock_path).is_ok() || lock_path.exists() {
        fs::remove_file(&taken)?;
    } else {
        // System plików bez twardych dowiązań.
        fs::rename(&taken, lock_path)?;
    }
    Ok(false)
}

/// Strażnik nabytej blokady aktualizatora.
///
/// Gwarantuje zwolnienie blokady przy normalnym zakończeniu lub dropie,
/// ale pod warunkiem, że blokada nadal należy do tej samej próby aktualizacji (Attempt ID).
/// Obca blokada nigdy nie zostanie usunięta przez strażnika innej próby.
#[derive(Debug)]
pub struct UpdateLockGuard {
    lock_path: PathBuf,
    attempt_id: UpdateAttemptId,
    is_released: bool,
}

impl UpdateLockGuard {
    /// Nabywa wyłączną blokadę pojedynczej aktualizacji w podanym installation_root.
    ///
    /// Semantyka atomowości:
    /// - Użycie `OpenOptions::new().write(true).create_new(true)` (`O_CREAT | O_EXCL` na POSIX, `CREATE_NEW` na Windows).
    /// - Wyklucza podatności TOCTOU obecne we wzorcach `if !exists() { create() }`.
    /// - Jeśli plik już istnieje, natychmiast zwraca `UpdaterError::LockContended`.
    pub fn acquire(
        installation_root: &Path,
        attempt_id: UpdateAttemptId,
    ) -> Result<Self, UpdaterError> {
        let lock_path = installation_root.join(UPDATE_LOCK_FILENAME);

        let record = UpdateLockRecord::new(attempt_id, installation_root.to_string_lossy().into());
        let record_bytes = serde_json::to_vec_pretty(&record).map_err(|e| {
            UpdaterError::LockCorrupt(format!("Błąd serializacji UpdateLockRecord: {e}"))
        })?;

        let mut file = match create_lock_file(&lock_path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let owner = read_owner(&lock_path)?;
                // Jedna próba odzyskania: przegrana oznacza, że blokadę ma już ktoś inny.
                if !is_abandoned(&owner)
                    || !remove_abandoned(installation_root, &lock_path, &owner)?
                {
                    return Err(contended(&owner));
                }
                create_lock_file(&lock_path).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        busy(&lock_path)
                    } else {
                        cannot_create(&lock_path, &e)
                    }
                })?
            }
            Err(e) => return Err(cannot_create(&lock_path, &e)),
        };

        if let Err(e) = file.write_all(&record_bytes) {
            let _ = fs::remove_file(&lock_path);
            return Err(UpdaterError::Io(format!(
                "Błąd zapisu rekordu blokady do {}: {e}",
                lock_path.display()
            )));
        }

        if let Err(e) = file.flush() {
            let _ = fs::remove_file(&lock_path);
            return Err(UpdaterError::Io(format!(
                "Błąd flush pliku blokady {}: {e}",
                lock_path.display()
            )));
        }

        if let Err(e) = file.sync_all() {
            let _ = fs::remove_file(&lock_path);
            return Err(UpdaterError::Io(format!(
                "Błąd sync_all pliku blokady {}: {e}",
                lock_path.display()
            )));
        }

        Ok(Self {
            lock_path,
            attempt_id,
            is_released: false,
        })
    }

    /// Jawne, kontrolowane zwolnienie blokady.
    /// Weryfikuje zgodność attempt_id przed usunięciem pliku.
    pub fn release(&mut self) -> Result<(), UpdaterError> {
        if self.is_released {
            return Ok(());
        }

        if self.lock_path.exists() {
            // Weryfikacja, czy plik blokady nadal należy do tej próby
            if let Ok(bytes) = fs::read(&self.lock_path)
                && let Ok(record) = serde_json::from_slice::<UpdateLockRecord>(&bytes)
                && record.attempt_id != self.attempt_id
            {
                return Err(UpdaterError::ForeignLock(format!(
                    "Próba zwolnienia obcej blokady: oczekiwano {}, na dysku {}",
                    self.attempt_id, record.attempt_id
                )));
            }

            fs::remove_file(&self.lock_path).map_err(|e| {
                UpdaterError::Io(format!(
                    "Nie można usunąć pliku blokady {}: {e}",
                    self.lock_path.display()
                ))
            })?;
        }

        self.is_released = true;
        Ok(())
    }

    /// Przekazuje blokadę innemu procesowi bez usuwania pliku (B-02, H-01).
    ///
    /// Strażnik przestaje zwalniać blokadę przy dropie. Zwalnia ją pomocnik aktualizacji
    /// po zakończeniu pracy albo pierwsze uruchomienie po instalacji
    /// ([`release_lock_for_attempt`]); obca próba nigdy jej nie usunie.
    pub fn hand_over(mut self) -> UpdateAttemptId {
        self.is_released = true;
        self.attempt_id
    }

    /// Identyfikator próby aktualizacji będącej właścicielem blokady.
    pub fn attempt_id(&self) -> UpdateAttemptId {
        self.attempt_id
    }

    /// Ścieżka do pliku blokady.
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for UpdateLockGuard {
    fn drop(&mut self) {
        if !self.is_released {
            let _ = self.release();
        }
    }
}

/// Wpisuje do blokady próby program, który ją teraz prowadzi: pomocnika zamiast zamkniętego już
/// SPLogbook. Dzięki temu nowy start programu wie, że podmiana plików jeszcze trwa
/// (`RG-4-MED-04`). `Ok(false)`: blokady nie ma albo należy do innej próby.
pub fn claim_lock_for_attempt(
    installation_root: &Path,
    attempt_id: UpdateAttemptId,
) -> Result<bool, UpdaterError> {
    let Some(mut record) = lock_of_attempt(installation_root, attempt_id) else {
        return Ok(false);
    };
    let me = UpdateLockRecord::new(attempt_id, String::new());
    record.pid = me.pid;
    record.sanitized_executable_identity = me.sanitized_executable_identity;
    let io = |e: &dyn std::fmt::Display| UpdaterError::Io(format!("{UPDATE_LOCK_FILENAME}: {e}"));
    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| io(&e))?;
    let temp = installation_root.join(format!(".update.lock.{}.tmp", me.pid));
    fs::write(&temp, bytes)
        .and_then(|()| fs::rename(&temp, installation_root.join(UPDATE_LOCK_FILENAME)))
        .map_err(|e| {
            let _ = fs::remove_file(&temp);
            io(&e)
        })?;
    Ok(true)
}

/// Blokada próby `attempt_id`, jeśli istnieje i da się ją odczytać.
pub(super) fn lock_of_attempt(
    installation_root: &Path,
    attempt_id: UpdateAttemptId,
) -> Option<UpdateLockRecord> {
    let bytes = fs::read(installation_root.join(UPDATE_LOCK_FILENAME)).ok()?;
    let record = serde_json::from_slice::<UpdateLockRecord>(&bytes).ok()?;
    (record.attempt_id == attempt_id).then_some(record)
}

/// Zwalnia przekazaną blokadę, jeśli nadal należy do próby `attempt_id`.
///
/// Zwraca `Ok(true)` po usunięciu pliku, `Ok(false)` gdy blokady nie ma albo należy do innej
/// próby (obca blokada zostaje nietknięta).
pub fn release_lock_for_attempt(
    installation_root: &Path,
    attempt_id: UpdateAttemptId,
) -> Result<bool, UpdaterError> {
    let lock_path = installation_root.join(UPDATE_LOCK_FILENAME);
    let bytes = match fs::read(&lock_path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(UpdaterError::Io(format!(
                "Nie można odczytać pliku blokady {}: {e}",
                lock_path.display()
            )));
        }
    };
    match serde_json::from_slice::<UpdateLockRecord>(&bytes) {
        Ok(record) if record.attempt_id == attempt_id => {
            fs::remove_file(&lock_path).map_err(|e| {
                UpdaterError::Io(format!(
                    "Nie można usunąć pliku blokady {}: {e}",
                    lock_path.display()
                ))
            })?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Sprawdza, czy dany plik blokady może zostać uznany za osierocony (Stale Lock).
///
/// Zasada bezpieczeństwa:
/// Sam brak procesu o danym PID (`stale_pid_alone_does_not_authorize_lock_removal`)
/// NIE upoważnia do automatycznego usunięcia blokady, ponieważ PID mógł zostać zrecyklingowany
/// lub proces mógł zawisnąć. Usunięcie wymaga wielu spójnych dowodów.
pub fn evaluate_lock_status(
    installation_root: &Path,
    active_attempt_id: Option<UpdateAttemptId>,
) -> Result<Option<UpdateLockRecord>, UpdaterError> {
    let lock_path = installation_root.join(UPDATE_LOCK_FILENAME);
    let bytes = match fs::read(&lock_path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(UpdaterError::Io(format!(
                "Nie można odczytać pliku blokady {}: {e}",
                lock_path.display()
            )));
        }
    };

    let record = serde_json::from_slice::<UpdateLockRecord>(&bytes).map_err(|_| {
        UpdaterError::LockCorrupt(format!(
            "Plik blokady {} zawiera uszkodzony rekord",
            lock_path.display()
        ))
    })?;

    if let Some(expected_attempt) = active_attempt_id
        && record.attempt_id != expected_attempt
    {
        return Err(UpdaterError::ForeignLock(format!(
            "Wykryto obcą blokadę próby {}, oczekiwano {}",
            record.attempt_id, expected_attempt
        )));
    }

    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contract: every updater JSON timestamp is a `jiff::Timestamp` written as RFC 3339 in
    /// UTC with `Z`; fractional seconds appear only when they are non-zero.
    #[test]
    fn updater_timestamps_serialize_as_rfc3339_zulu_and_round_trip() {
        let whole: Timestamp = "2026-11-18T08:01:02Z".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&whole).unwrap(),
            "\"2026-11-18T08:01:02Z\""
        );
        let fractional: Timestamp = "2026-11-18T08:01:02.123456789Z".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&fractional).unwrap(),
            "\"2026-11-18T08:01:02.123456789Z\""
        );
        // The PowerShell fallback writes `yyyy-MM-ddTHH:mm:ssZ`; an explicit `+00:00`
        // offset is the same instant. Both must be read.
        for input in ["\"2026-11-18T08:01:02Z\"", "\"2026-11-18T08:01:02+00:00\""] {
            assert_eq!(serde_json::from_str::<Timestamp>(input).unwrap(), whole);
        }
        // Without an offset the value is not an instant and must be rejected.
        assert!(serde_json::from_str::<Timestamp>("\"2026-11-18T08:01:02\"").is_err());

        let mut record = UpdateLockRecord::new(UpdateAttemptId::generate(), "install".into());
        record.creation_time = fractional;
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["creation_time"], "2026-11-18T08:01:02.123456789Z");
        let back: UpdateLockRecord = serde_json::from_value(json).unwrap();
        assert_eq!(back, record);
    }
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn abandoned_lock(root: &Path) -> UpdateLockRecord {
        let mut record = UpdateLockRecord::new(UpdateAttemptId::generate(), "test".into());
        record.creation_time =
            Timestamp::from_second(Timestamp::now().as_second() - STALE_LOCK_AGE_SECS - 60)
                .unwrap();
        let bytes = serde_json::to_vec_pretty(&record).unwrap();
        fs::write(root.join(UPDATE_LOCK_FILENAME), bytes).unwrap();
        record
    }

    fn owner_of(root: &Path) -> UpdateAttemptId {
        read_owner(&root.join(UPDATE_LOCK_FILENAME))
            .unwrap()
            .attempt_id
    }

    /// `F-LOW-09`: porzuconą blokadę odzyskuje dokładnie jedna z równoległych prób.
    #[test]
    fn v160_5b_only_one_attempt_recovers_an_abandoned_lock() {
        for round in 0..200 {
            let temp = tempfile::tempdir().unwrap();
            abandoned_lock(temp.path());
            let gate = Arc::new(std::sync::Barrier::new(6));
            let attempts: Vec<_> = (0..6)
                .map(|_| {
                    let (root, gate) = (temp.path().to_path_buf(), Arc::clone(&gate));
                    thread::spawn(move || {
                        gate.wait();
                        UpdateLockGuard::acquire(&root, UpdateAttemptId::generate())
                    })
                })
                .collect();
            let results: Vec<_> = attempts.into_iter().map(|t| t.join().unwrap()).collect();
            let winners: Vec<_> = results.iter().flatten().collect();
            assert!(
                winners.len() <= 1,
                "round {round}: {} winners",
                winners.len()
            );
            assert!(
                results
                    .iter()
                    .all(|result| matches!(result, Ok(_) | Err(UpdaterError::LockContended(_))))
            );
            if let Some(winner) = winners.first() {
                assert_eq!(owner_of(temp.path()), winner.attempt_id(), "round {round}");
            }
            drop(results);
            let left: Vec<_> = fs::read_dir(temp.path()).unwrap().flatten().collect();
            assert!(left.len() <= 1, "round {round}: {left:?}");
        }
    }

    /// `F-LOW-09`: blokada założona po naszym odczycie przez kogoś innego zostaje.
    #[test]
    fn v160_5b_recovery_never_removes_a_fresh_lock() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let lock_path = root.join(UPDATE_LOCK_FILENAME);
        let seen = abandoned_lock(root);
        fs::remove_file(&lock_path).unwrap();
        let fresh = UpdateLockGuard::acquire(root, UpdateAttemptId::generate()).unwrap();
        assert!(!remove_abandoned(root, &lock_path, &seen).unwrap());
        assert!(!take_and_remove(&lock_path, &seen).unwrap());
        assert_eq!(owner_of(root), fresh.attempt_id());
        drop(fresh);

        // Ktoś już odzyskuje: druga próba niczego nie usuwa.
        let seen = abandoned_lock(root);
        let busy = fs::File::create(root.join(RECOVERY_FILENAME)).unwrap();
        busy.lock().unwrap();
        let refused = UpdateLockGuard::acquire(root, UpdateAttemptId::generate());
        assert!(matches!(refused, Err(UpdaterError::LockContended(_))));
        assert_eq!(owner_of(root), seen.attempt_id);
        drop(busy);
        // Proces uruchamiany w tej chwili przez inny test ma do `exec` kopię uchwytu `busy`,
        // więc blokada może zniknąć chwilę po `drop`.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match UpdateLockGuard::acquire(root, UpdateAttemptId::generate()) {
                Ok(_) => break,
                Err(UpdaterError::LockContended(_)) if std::time::Instant::now() < deadline => {
                    assert_eq!(owner_of(root), seen.attempt_id);
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => panic!("{e:?}"),
            }
        }
    }

    #[test]
    fn first_update_attempt_acquires_lock() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let guard = UpdateLockGuard::acquire(temp.path(), attempt).expect("Pomyślne nabycie locka");
        assert!(guard.lock_path().exists());
        assert_eq!(guard.attempt_id(), attempt);
    }

    #[test]
    fn second_update_attempt_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let attempt1 = UpdateAttemptId::generate();
        let attempt2 = UpdateAttemptId::generate();

        let _guard1 = UpdateLockGuard::acquire(temp.path(), attempt1).expect("Nabycie 1");
        let res2 = UpdateLockGuard::acquire(temp.path(), attempt2);
        assert!(matches!(res2, Err(UpdaterError::LockContended(_))));
    }

    #[test]
    fn lock_creation_is_atomic() {
        let temp = tempfile::tempdir().unwrap();
        let lock_file = temp.path().join(UPDATE_LOCK_FILENAME);
        assert!(!lock_file.exists());

        let attempt = UpdateAttemptId::generate();
        let guard = UpdateLockGuard::acquire(temp.path(), attempt).unwrap();
        assert!(lock_file.exists());
        drop(guard);
        assert!(!lock_file.exists());
    }

    #[test]
    fn lock_guard_releases_own_lock() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let mut guard = UpdateLockGuard::acquire(temp.path(), attempt).unwrap();
        assert!(temp.path().join(UPDATE_LOCK_FILENAME).exists());
        guard.release().unwrap();
        assert!(!temp.path().join(UPDATE_LOCK_FILENAME).exists());
    }

    #[test]
    fn lock_guard_does_not_remove_foreign_lock() {
        let temp = tempfile::tempdir().unwrap();
        let attempt1 = UpdateAttemptId::generate();
        let attempt2 = UpdateAttemptId::generate();

        let mut guard1 = UpdateLockGuard::acquire(temp.path(), attempt1).unwrap();

        // Symulacja podmienienia rekordu blokady na obcą próbę (attempt2)
        let foreign_record = UpdateLockRecord::new(attempt2, "test_root".into());
        let foreign_bytes = serde_json::to_vec_pretty(&foreign_record).unwrap();
        std::fs::write(guard1.lock_path(), foreign_bytes).unwrap();

        // Próba zwolnienia przez guard1 nie może usunąć pliku obcej blokady
        let res = guard1.release();
        assert!(matches!(res, Err(UpdaterError::ForeignLock(_))));
        assert!(temp.path().join(UPDATE_LOCK_FILENAME).exists());
    }

    #[test]
    fn corrupt_lock_is_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let lock_file = temp.path().join(UPDATE_LOCK_FILENAME);
        std::fs::write(&lock_file, b"NOT A VALID JSON LOCK RECORD").unwrap();

        let attempt = UpdateAttemptId::generate();
        let res = UpdateLockGuard::acquire(temp.path(), attempt);
        assert!(matches!(res, Err(UpdaterError::LockCorrupt(_))));
    }

    #[test]
    fn mismatched_attempt_cannot_release_lock() {
        let temp = tempfile::tempdir().unwrap();
        let attempt1 = UpdateAttemptId::generate();
        let attempt2 = UpdateAttemptId::generate();

        let _guard = UpdateLockGuard::acquire(temp.path(), attempt1).unwrap();
        let eval_res = evaluate_lock_status(temp.path(), Some(attempt2));
        assert!(matches!(eval_res, Err(UpdaterError::ForeignLock(_))));
    }

    #[test]
    fn stale_pid_alone_does_not_authorize_lock_removal() {
        let temp = tempfile::tempdir().unwrap();
        let lock_file = temp.path().join(UPDATE_LOCK_FILENAME);

        // Rekord blokady z martwym PID
        let record = UpdateLockRecord {
            record_version: UPDATE_LOCK_RECORD_VERSION,
            attempt_id: UpdateAttemptId::generate(),
            pid: 999_999, // Fikcyjny martwy PID
            process_start_identity: None,
            installation_identity: "test_root".into(),
            creation_time: Timestamp::now(),
            sanitized_executable_identity: "SPLogbook".into(),
        };
        std::fs::write(&lock_file, serde_json::to_vec_pretty(&record).unwrap()).unwrap();

        // Próba nabycia nowej blokady musi zwrócić LockContended, a nie usunąć starą blokadę
        let new_attempt = UpdateAttemptId::generate();
        let res = UpdateLockGuard::acquire(temp.path(), new_attempt);
        assert!(matches!(res, Err(UpdaterError::LockContended(_))));
        assert!(lock_file.exists());
    }

    #[test]
    fn lock_record_contains_no_secret() {
        let record = UpdateLockRecord::new(UpdateAttemptId::generate(), "C:\\SPLogbook".into());
        let serialized = serde_json::to_string(&record).unwrap();
        assert!(!serialized.contains("secret"));
        assert!(!serialized.contains("password"));
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("key"));
        assert!(!serialized.contains("callsign"));
    }

    #[test]
    fn concurrent_lock_stress_has_single_winner() {
        let temp = tempfile::tempdir().unwrap();
        let temp_path = Arc::new(temp.path().to_path_buf());
        let num_threads = 20;

        // Niezmiennik bezpieczeństwa: co najwyżej JEDEN równoczesny posiadacz.
        // Liczba przejęć w całej historii nie jest ograniczona — blokada jest
        // zwalniana, więc kolejny wątek może ją legalnie przejąć.
        let holders = Arc::new(AtomicUsize::new(0));
        let max_simultaneous_holders = Arc::new(AtomicUsize::new(0));
        let acquisitions = Arc::new(AtomicUsize::new(0));
        let rejections = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(std::sync::Barrier::new(num_threads));

        let mut handles = Vec::new();
        for _ in 0..num_threads {
            let t_path = Arc::clone(&temp_path);
            let t_holders = Arc::clone(&holders);
            let t_max = Arc::clone(&max_simultaneous_holders);
            let t_acquisitions = Arc::clone(&acquisitions);
            let t_rejections = Arc::clone(&rejections);
            let t_start = Arc::clone(&start);

            handles.push(thread::spawn(move || {
                // Deterministyczny punkt startowy: wszystkie wątki startują razem.
                t_start.wait();

                let attempt = UpdateAttemptId::generate();
                match UpdateLockGuard::acquire(&t_path, attempt) {
                    Ok(guard) => {
                        let concurrent = t_holders.fetch_add(1, Ordering::SeqCst) + 1;
                        t_max.fetch_max(concurrent, Ordering::SeqCst);
                        t_acquisitions.fetch_add(1, Ordering::SeqCst);

                        // Krótkie przytrzymanie zwiększa szansę na rywalizację.
                        // Nie jest kryterium poprawnego wyniku.
                        thread::sleep(std::time::Duration::from_millis(20));

                        assert_eq!(
                            t_holders.fetch_sub(1, Ordering::SeqCst),
                            1,
                            "naruszenie niezmiennika: dwóch równoczesnych posiadaczy blokady"
                        );
                        drop(guard);
                    }
                    Err(UpdaterError::LockContended(_)) => {
                        t_rejections.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(error) => panic!("Nieoczekiwany błąd rywalizacji blokady: {error:?}"),
                }
            }));
        }

        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(
            max_simultaneous_holders.load(Ordering::SeqCst),
            1,
            "MAX_SIMULTANEOUS_HOLDERS musi wynosić dokładnie 1"
        );
        assert!(
            acquisitions.load(Ordering::SeqCst) >= 1,
            "co najmniej jeden wątek musi przejąć blokadę"
        );
        assert_eq!(
            acquisitions.load(Ordering::SeqCst) + rejections.load(Ordering::SeqCst),
            num_threads,
            "każdy wątek musi zakończyć się przejęciem albo odrzuceniem"
        );
        assert_eq!(
            holders.load(Ordering::SeqCst),
            0,
            "po zakończeniu wszystkich wątków żaden posiadacz nie może pozostać"
        );
    }

    #[test]
    fn handed_over_lock_survives_the_guard_and_only_its_attempt_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let guard = UpdateLockGuard::acquire(dir.path(), attempt).unwrap();
        assert_eq!(guard.hand_over(), attempt);
        let lock_path = dir.path().join(UPDATE_LOCK_FILENAME);
        assert!(
            lock_path.exists(),
            "a handed-over lock stays for the helper"
        );
        assert!(matches!(
            UpdateLockGuard::acquire(dir.path(), UpdateAttemptId::generate()),
            Err(UpdaterError::LockContended(_))
        ));

        assert!(!release_lock_for_attempt(dir.path(), UpdateAttemptId::generate()).unwrap());
        assert!(
            lock_path.exists(),
            "a foreign attempt must not remove the lock"
        );
        assert!(release_lock_for_attempt(dir.path(), attempt).unwrap());
        assert!(!lock_path.exists());
        assert!(!release_lock_for_attempt(dir.path(), attempt).unwrap());
    }

    /// `RG-4-MED-04`: pomocnik wpisuje siebie, a cudzej blokady nie rusza.
    #[test]
    fn v160_7c_the_helper_claims_only_its_own_lock() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        assert!(
            !claim_lock_for_attempt(temp.path(), attempt).unwrap(),
            "no lock"
        );
        let mut record = UpdateLockRecord::new(attempt, "root".into());
        (record.pid, record.sanitized_executable_identity) = (1, "SPLogbook.exe".into());
        let path = temp.path().join(UPDATE_LOCK_FILENAME);
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(!claim_lock_for_attempt(temp.path(), UpdateAttemptId::generate()).unwrap());
        assert_eq!(lock_of_attempt(temp.path(), attempt).unwrap().pid, 1);
        assert!(claim_lock_for_attempt(temp.path(), attempt).unwrap());
        let owner = lock_of_attempt(temp.path(), attempt).unwrap();
        assert_eq!(owner.pid, std::process::id());
        assert_eq!(owner.installation_identity, "root");
        assert_eq!(
            fs::read_dir(temp.path()).unwrap().count(),
            1,
            "no leftovers"
        );
    }
}
