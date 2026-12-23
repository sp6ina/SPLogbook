// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ocena spotów klastra względem aktywnego dziennika (`v1.6.0` #1, `1C.1`): podłączenie
//! migawki „needed” ([`crate::gui::state::needed`]) do potoku dziennika i odznak.

use super::SpLogApp;
use crate::cluster::spot_info::{self, SpotMode};
use crate::cluster::telnet::DxSpot;
use crate::core::log_index::loader::steps;
use crate::core::spot_need::{SpotAssessment, SpotFacts, assess};
use crate::gui::state::cluster::BadgeBasis;
use crate::gui::state::spot_filter::StatusFilter;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Najwięcej ocen w cache. Lista ma najwyżej 5000 spotów; reszta to spoty, które już z niej
/// zniknęły.
const BADGE_CACHE_LIMIT: usize = 20_000;

/// Skrót wszystkiego, co wyznacza ocenę spotu przy tych samych zasadach i planie pasm: znak,
/// pasmo i emisja (z komentarza, częstotliwości albo znacznika FT8).
fn badge_key(spot: &DxSpot) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&spot.dx_call, &spot.band, &spot.comment).hash(&mut hasher);
    (spot.frequency_khz.to_bits(), spot.is_ft8).hash(&mut hasher);
    hasher.finish()
}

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

    /// Nakłada odłożone delty na migawkę „needed” albo zleca jej wczytanie. Wołane na początku
    /// każdej klatki, po odebraniu delt; bez zmian kosztuje porównanie dziennika.
    pub(crate) fn poll_needed_snapshot(&mut self) {
        if self.log.halted {
            return;
        }
        let wake = self.repaint_waker();
        let journal = &self.active_journal.id;
        let index_ready = self
            .log
            .index
            .as_ref()
            .is_some_and(|index| index.journal_id() == journal);
        // Na starcie tabela i podpowiedzi znaków mają pierwszeństwo przed odznakami.
        let loading = self.log.pending_steps & (steps::INDEX | steps::SCP) != 0;
        let may_load = index_ready && !loading && self.log.deltas.is_some();
        self.cluster
            .needed
            .poll(journal, may_load, &self.services.db, wake);
    }

    /// Czeka (najwyżej `timeout`), aż migawka „needed” odpowiada bieżącemu dziennikowi. Dla
    /// testów i pomiaru.
    pub fn settle_needed(&mut self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            self.poll_log_pipeline();
            if self.cluster.needed.is_settled(&self.active_journal.id) {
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
        assess(
            snapshot.map(Arc::as_ref),
            &facts,
            &self.config.cluster_spots.need,
        )
    }

    /// Emisja spotu z komentarza albo planu pasm operatora.
    pub(crate) fn spot_mode(&self, spot: &DxSpot) -> Option<SpotMode> {
        spot_info::spot_mode(
            &spot.comment,
            spot_info::spot_freq_hz(spot.frequency_khz),
            spot.is_ft8,
            self.config.active_bandplan(),
        )
    }

    /// Opróżnia cache ocen, gdy zmieniła się migawka dziennika, zasady oceny albo plan pasm.
    fn refresh_badges(&mut self) {
        let version = self.cluster.needed.version(&self.active_journal.id);
        let basis = &self.cluster.badge_basis;
        if basis.version == version
            && basis.rules == self.config.cluster_spots.need
            && basis.bandplan == self.config.bandplan
        {
            return;
        }
        self.cluster.badge_basis = BadgeBasis {
            version,
            rules: self.config.cluster_spots.need.clone(),
            bandplan: self.config.bandplan.clone(),
        };
        self.cluster.clear_badges();
    }

    fn cached_assessment(&mut self, spot: &DxSpot) -> SpotAssessment {
        let key = badge_key(spot);
        if let Some(&assessment) = self.cluster.badge_cache.get(&key) {
            return assessment;
        }
        let mode = self.spot_mode(spot);
        let mode_name = mode.as_ref().map(SpotMode::log_mode);
        let assessment = self.assess_spot(&spot.dx_call, &spot.band, mode_name);
        if self.cluster.badge_cache.len() >= BADGE_CACHE_LIMIT {
            self.cluster.badge_cache.clear();
        }
        self.cluster.badge_cache.insert(key, assessment);
        assessment
    }

    /// Ocena spotu (status i powód) z cache wspólnego dla tabeli klastra, panoramy pasma,
    /// panoramy SDR i wtyczek. Dopóki migawka dziennika nie jest wczytana, każdy spot jest
    /// zwykły. Gdy emisja jest nieznana, liczą się tylko kraj i pasmo.
    pub(crate) fn spot_assessment(&mut self, spot: &DxSpot) -> SpotAssessment {
        self.refresh_badges();
        self.cached_assessment(spot)
    }

    /// Filtr statusu obowiązujący teraz: bez migawki dziennika niczego nie ukrywa.
    pub(crate) fn active_status_filter(&self) -> StatusFilter {
        if self
            .cluster
            .needed
            .snapshot(&self.active_journal.id)
            .is_some()
        {
            StatusFilter::parse(&self.cluster.filter_status)
        } else {
            StatusFilter::All
        }
    }

    /// Oceny wszystkich spotów listy, w jej kolejności, w `cluster.statuses`. Liczone od nowa
    /// tylko po zmianie listy, migawki dziennika, zasad oceny albo planu pasm.
    pub(crate) fn refresh_spot_statuses(&mut self) {
        self.refresh_badges();
        let key = (self.cluster.spots.version(), self.cluster.badge_epoch);
        if self.cluster.statuses.key == Some(key) {
            return;
        }
        let spots = std::mem::take(&mut self.cluster.spots);
        let mut list = std::mem::take(&mut self.cluster.statuses.list);
        list.clear();
        list.extend(spots.iter().map(|spot| self.cached_assessment(spot)));
        self.cluster.spots = spots;
        self.cluster.statuses.list = list;
        self.cluster.statuses.key = Some(key);
        self.cluster.statuses.rebuilds += 1;
    }
}
