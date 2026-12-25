// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Podgląd reguły alertu (`v1.6.0` #1, `1D`): które spoty z listy spełniają warunki i który
//! warunek nie jest spełniony. Liczy tym samym kodem co alert, ale niczego nie odtwarza, nie
//! pokazuje dymków i nie dopisuje historii.

use crate::cluster::telnet::DxSpot;
use crate::core::spot_alert::{AlertConditions, Condition};
use crate::gui::app::SpLogApp;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Najwięcej przykładów pod liczbą spotów.
const EXAMPLES: usize = 5;

/// Od czego poza spotem zależy wynik.
#[derive(Debug, Clone, PartialEq)]
struct Basis {
    when: AlertConditions,
    badges: u64,
    lotw: u64,
    eqsl_ag: u64,
    station: (String, String),
    day: i64,
}

/// Wynik podglądu. Lista jest sprawdzana po kawałku, a potem w każdej klatce tylko nowe i
/// zmienione spoty.
#[derive(Debug, Default)]
pub struct RulePreview {
    basis: Option<Basis>,
    results: HashMap<u64, bool>,
    pub matching: usize,
    /// Pozycje pierwszych pasujących spotów na liście.
    pub examples: Vec<usize>,
    /// Część listy nie jest jeszcze sprawdzona.
    pub pending: bool,
}

impl RulePreview {
    /// Najwięcej spotów sprawdzanych w jednej klatce.
    pub const PER_FRAME: usize = 150;
}

/// Wersja spotu: scalenie z nowym zgłoszeniem ją zmienia.
fn spot_version(spot: &DxSpot) -> u64 {
    let mut hasher = DefaultHasher::new();
    let origin = &spot.origin;
    (&spot.dx_call, &spot.band, spot.frequency_khz.to_bits()).hash(&mut hasher);
    (origin.first_seen, spot.received_at, origin.reports).hash(&mut hasher);
    hasher.finish()
}

impl SpLogApp {
    /// Uzupełnia podgląd reguły o spoty, których jeszcze nie sprawdzono.
    pub(crate) fn update_alert_preview(&mut self, when: &AlertConditions, now: i64) {
        self.refresh_badges();
        let station = &self.config.station;
        let basis = Basis {
            when: when.clone(),
            badges: self.cluster.badge_epoch,
            lotw: self.cluster.alerts.lotw.version(),
            eqsl_ag: self.cluster.alerts.eqsl_ag.version(),
            station: (station.callsign.clone(), station.gridsquare.clone()),
            day: now.div_euclid(86_400),
        };
        let mut preview = std::mem::take(&mut self.cluster.alerts.window.preview);
        if preview.basis.as_ref() != Some(&basis) {
            preview = RulePreview {
                basis: Some(basis),
                ..RulePreview::default()
            };
        }
        let listed = self.cluster.spots.len();
        if preview.results.len() > 2 * listed + RulePreview::PER_FRAME {
            // Wyniki spotów, których już nie ma na liście.
            let current: std::collections::HashSet<u64> =
                self.cluster.spots.iter().map(spot_version).collect();
            preview.results.retain(|spot, _| current.contains(spot));
        }
        preview.matching = 0;
        preview.examples.clear();
        preview.pending = false;
        let mut left = RulePreview::PER_FRAME;
        for index in 0..listed {
            let spot = &self.cluster.spots[index];
            let version = spot_version(spot);
            let matches = match preview.results.get(&version) {
                Some(matches) => *matches,
                None if left == 0 => {
                    preview.pending = true;
                    continue;
                }
                None => {
                    left -= 1;
                    let spot = spot.clone();
                    let matches = self.unmet_conditions(when, &spot, now).is_empty();
                    preview.results.insert(version, matches);
                    matches
                }
            };
            if matches {
                preview.matching += 1;
                if preview.examples.len() < EXAMPLES {
                    preview.examples.push(index);
                }
            }
        }
        if preview.pending {
            self.runtime.request_repaint();
        }
        self.cluster.alerts.window.preview = preview;
    }

    /// Warunki reguły, których spot nie spełnia.
    pub(crate) fn unmet_conditions(
        &mut self,
        when: &AlertConditions,
        spot: &DxSpot,
        now: i64,
    ) -> Vec<Condition> {
        let rating = self.spot_rating(spot);
        let uses = |condition: Condition| condition.is_set(when);
        when.unmet(&self.alert_facts(spot, rating, None, now, uses))
    }
}
