// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wysyłka QSO zaraz po zapisie (`v1.6.0` #4, `4B`): które serwisy operator włączył.
//!
//! Ustawienia trzyma okno programu, a zapis robi [`super::QsoIngestor`] w tej samej transakcji co
//! QSO, więc przerwanie programu nie zostawi QSO bez pozycji w kolejce.

use crate::core::database::LogDatabase;
use crate::core::database::upload_queue::Enqueue;
use crate::core::upload_plan::UploadTarget;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

type Wake = Box<dyn Fn(UploadTarget) + Send + Sync>;

#[derive(Default)]
struct Inner {
    /// Bit na serwis, w kolejności [`UploadTarget::ALL`].
    services: AtomicU8,
    lotw_collect_secs: AtomicU64,
    wake: OnceLock<Wake>,
}

/// Włączone serwisy; kopie dzielą jeden stan.
#[derive(Clone, Default)]
pub struct LiveUploads(Arc<Inner>);

impl std::fmt::Debug for LiveUploads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LiveUploads").field(&self.enabled()).finish()
    }
}

impl LiveUploads {
    /// Ustawia włączone serwisy i czas zbierania paczki LoTW.
    pub fn set(&self, enabled: &[UploadTarget], lotw_collect_secs: u64) {
        let mut mask = 0;
        for (bit, target) in UploadTarget::ALL.iter().enumerate() {
            if enabled.contains(target) {
                mask |= 1 << bit;
            }
        }
        self.0
            .lotw_collect_secs
            .store(lotw_collect_secs, Ordering::Relaxed);
        self.0.services.store(mask, Ordering::Release);
    }

    #[must_use]
    pub fn enabled(&self) -> Vec<UploadTarget> {
        let mask = self.0.services.load(Ordering::Acquire);
        UploadTarget::ALL
            .into_iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, target)| target)
            .collect()
    }

    /// Sygnał „w kolejce serwisu jest nowe QSO”. Ustawiany raz.
    pub fn on_enqueued(&self, wake: impl Fn(UploadTarget) + Send + Sync + 'static) {
        let _ = self.0.wake.set(Box::new(wake));
    }

    pub(super) fn wake(&self, targets: &[UploadTarget]) {
        if let Some(wake) = self.0.wake.get() {
            targets.iter().copied().for_each(wake);
        }
    }

    /// Dopisuje zapisane QSO do kolejek; w transakcji zapisu QSO.
    pub(super) fn enqueue(
        &self,
        db: &LogDatabase,
        qso_id: i64,
        targets: &[UploadTarget],
    ) -> rusqlite::Result<()> {
        for target in targets {
            let how = match (target, self.0.lotw_collect_secs.load(Ordering::Relaxed)) {
                // Każdy podpis TQSL to osobny plik i osobne połączenie: QSO wychodzą razem.
                (UploadTarget::Lotw, secs) if secs > 0 => Enqueue::CollectUntil(
                    db.upload_collect_until(*target)?
                        .unwrap_or_else(|| super::unix_now().saturating_add(secs)),
                ),
                _ => Enqueue::Now,
            };
            db.enqueue_upload(qso_id, *target, how)?;
        }
        Ok(())
    }
}
