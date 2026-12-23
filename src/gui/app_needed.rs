// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ocena spotów klastra względem aktywnego dziennika (`v1.6.0` #1, `1C.1`): podłączenie
//! migawki „needed” ([`crate::gui::state::needed`]) do potoku dziennika i odznak.

use super::SpLogApp;
use crate::core::awards::Sponsor;
use crate::core::spot_need::{SpotAssessment, SpotFacts, assess};
use std::sync::Arc;

/// Polityka potwierdzeń odznak: karta albo LoTW, bez eQSL (DXCC).
const BADGE_SPONSOR: Sponsor = Sponsor::ArrlCq;

impl SpLogApp {
    /// Budzi okno z wątku tła (nowy wynik do odebrania w następnej klatce).
    pub(crate) fn repaint_waker(&self) -> impl Fn() + Clone + Send + Sync + 'static {
        let ctx = Arc::clone(&self.runtime.egui_ctx);
        move || {
            if let Ok(guard) = ctx.lock()
                && let Some(ctx) = guard.as_ref()
            {
                ctx.request_repaint();
            }
        }
    }

    /// Odbiera migawkę „needed” i zleca nową po zmianie dziennika. Wołane w każdej klatce po
    /// nałożeniu delt na indeks; bez zmian kosztuje porównanie klucza.
    pub(crate) fn poll_needed_snapshot(&mut self) {
        if self.log.halted {
            return;
        }
        let wake = self.repaint_waker();
        self.cluster.needed.poll(
            &self.active_journal.id,
            self.log_view.log_revision,
            self.log.index.as_ref(),
            &self.services.db,
            wake,
        );
    }

    /// Czeka (najwyżej `timeout`), aż migawka „needed” odpowiada bieżącemu dziennikowi. Dla
    /// testów i pomiaru.
    pub fn settle_needed(&mut self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            self.poll_log_pipeline();
            let needed = &self.cluster.needed;
            if needed.is_current(&self.active_journal.id, self.log_view.log_revision) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Ocena stacji spotu: status i powód. Bez migawki aktywnego dziennika — zwykły spot.
    pub(crate) fn assess_spot(&self, call: &str, band: &str, mode: Option<&str>) -> SpotAssessment {
        let snapshot = self.cluster.needed.snapshot(&self.active_journal.id);
        let dxcc = snapshot
            .and_then(|_| self.services.prefix_matcher.lookup(call))
            .map(|info| info.dxcc);
        let facts = SpotFacts {
            call,
            dxcc,
            band,
            mode,
        };
        assess(snapshot.map(Arc::as_ref), &facts, BADGE_SPONSOR)
    }
}
