// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ocena spotów klastra względem aktywnego dziennika (`v1.6.0` #1, `1C.1`): podłączenie
//! migawki „needed” ([`crate::gui::state::needed`]) do potoku dziennika i odznak.

#[path = "app_call_advice.rs"]
pub(crate) mod call_advice;

use super::SpLogApp;
use crate::cluster::spot_awards::{SpotAward, SpotRefs};
use crate::cluster::spot_info::{self, SpotMode};
use crate::cluster::telnet::DxSpot;
use crate::core::contest_spot::{ContestScope, OwnStation};
use crate::core::log_index::loader::steps;
use crate::core::spot_need::{SpotFacts, assess, station_key};
use crate::gui::contest_spot_view::assess_contest;
use crate::gui::spot_refs::reference_line;
use crate::gui::state::cluster::{BadgeBasis, CachedBadge, SpotRefList};
use crate::gui::state::needed::Touched;
use crate::gui::state::spot_filter::{ContestFilter, SpotFilter, StatusFilter};
use crate::gui::state::spot_mark::SpotRating;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Najwięcej ocen w cache. Lista ma najwyżej 5000 spotów; reszta to spoty, które już z niej
/// zniknęły.
const BADGE_CACHE_LIMIT: usize = 20_000;

/// Skrót wszystkiego, co wyznacza ocenę spotu przy tych samych zasadach i planie pasm: znak,
/// pasmo i emisja (ze zgłoszenia, komentarza, znacznika FT8 albo częstotliwości).
fn badge_key(spot: &DxSpot) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&spot.dx_call, &spot.band, &spot.comment).hash(&mut hasher);
    (spot.frequency_khz.to_bits(), spot.is_ft8).hash(&mut hasher);
    let reported = spot.origin.mode.as_ref();
    reported
        .map(|reported| reported.mode.log_mode())
        .hash(&mut hasher);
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
            .poll(journal, may_load, &self.services.db, wake.clone());
        // Sesja zawodów jest wczytywana także przy zamkniętym oknie zawodów.
        match self.contest_scope() {
            Some(scope) => {
                let db = &self.services.db;
                self.cluster
                    .contest
                    .session
                    .poll(&scope, may_load, db, wake);
            }
            None => self.cluster.contest.session.clear(),
        }
    }

    /// Zakres statusów zawodów: aktywna sesja aktywnego dziennika, własna stacja (jak w wyniku
    /// zawodów) i strefy krajów.
    pub(crate) fn contest_scope(&mut self) -> Option<ContestScope> {
        self.active_contest_session()?;
        let matcher = &self.services.prefix_matcher;
        let version = Some(matcher.rules_version());
        if self.cluster.contest.country_zones.0 != version {
            self.cluster.contest.country_zones = (version, Arc::new(matcher.country_zones()));
        }
        let station = &self.config.station;
        let country = matcher.lookup(&station.callsign);
        let own = OwnStation {
            dxcc: self.own_contest_dxcc(),
            cq_zone: station.cq_zone as u8,
            itu_zone: station.itu_zone,
            continent: country.map(|country| country.continent).unwrap_or_default(),
        };
        let session = self.active_contest_session()?;
        let mut custom = self.config.custom_contests.iter();
        let custom = custom.any(|contest| contest.name == session.contest_name);
        let zones = Arc::clone(&self.cluster.contest.country_zones.1);
        Some(ContestScope::new(session, custom, own, zones))
    }

    /// Czeka (najwyżej `timeout`), aż migawki spotów odpowiadają bieżącemu dziennikowi. Dla
    /// testów i pomiaru.
    pub fn settle_needed(&mut self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            self.poll_log_pipeline();
            let scope = self.contest_scope();
            let contest = scope.is_none_or(|scope| self.cluster.contest.session.is_settled(&scope));
            if contest && self.cluster.needed.is_settled(&self.active_journal.id) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Ocena stacji spotu (status i powód) z krajem i stacją, od których zależy. Bez migawki
    /// aktywnego dziennika — zwykły spot.
    pub(crate) fn assess_spot(&self, call: &str, band: &str, mode: Option<&str>) -> CachedBadge {
        let snapshot = self.cluster.needed.snapshot(&self.active_journal.id);
        let country = self.services.prefix_matcher.lookup(call);
        let facts = SpotFacts {
            call,
            dxcc: country.as_ref().map(|info| info.dxcc),
            band,
            mode,
        };
        let rules = &self.config.cluster_spots.need;
        let session = self.contest_spots();
        let contest = session.map(|qsos| assess_contest(qsos, call, band, mode, country.as_ref()));
        let workable = contest.as_ref().is_some_and(|c| c.need.is_workable());
        let contact = session.filter(|_| workable);
        CachedBadge {
            rating: SpotRating {
                assessment: assess(snapshot.map(Arc::as_ref), &facts, rules),
                contest: contest.as_ref().map(|contest| contest.need),
                contact: contact.map(|qsos| qsos.contact_key(call, band, mode)),
                mults: contest
                    .as_ref()
                    .map(crate::core::contest_spot::ContestAssessment::mult_keys)
                    .unwrap_or_default(),
            },
            dxcc: facts.dxcc,
            station: mode.map(|mode| station_key(call, band, mode, None)),
            contest_basis: contest
                .map(|contest| contest.depends_on)
                .unwrap_or_default(),
        }
    }

    /// Emisja spotu ze zgłoszeń albo planu pasm operatora.
    pub(crate) fn spot_mode(&self, spot: &DxSpot) -> Option<SpotMode> {
        spot_info::mode_of(spot, self.config.active_bandplan())
    }

    /// Usuwa z cache oceny, które mogły się zmienić: po zmianie QSO tylko spotów tego samego
    /// kraju i tej samej stacji, a po wczytaniu migawki, zmianie zasad oceny, plików krajów albo
    /// planu pasm — wszystkie.
    pub(crate) fn refresh_badges(&mut self) {
        let version = self.cluster.needed.version(&self.active_journal.id);
        let contest = match self.contest_spots() {
            Some(_) => self.cluster.contest.session.current_version(),
            None => 0,
        };
        let countries = self.services.prefix_matcher.rules_version();
        let basis = &mut self.cluster.badge_basis;
        let same_rules = basis.rules == self.config.cluster_spots.need
            && basis.countries == countries
            && basis.bandplan == self.config.bandplan;
        if same_rules && basis.version == version && basis.contest == contest {
            return;
        }
        // `None` — zmienić się mogło wszystko.
        let needed_touched = if basis.version == version {
            Some(Touched::default())
        } else {
            let touched = self.cluster.needed.take_touched(basis.version);
            touched.filter(|_| version != 0)
        };
        let contest_touched = if basis.contest == contest {
            Some(HashSet::default())
        } else {
            let touched = self.cluster.contest.session.take_touched(basis.contest);
            touched.filter(|_| contest != 0)
        };
        if let (true, Some(needed), Some(session)) = (same_rules, needed_touched, contest_touched) {
            basis.version = version;
            basis.contest = contest;
            self.cluster.badge_cache.retain(|_, badge| {
                !needed.affects(badge.dxcc, badge.station)
                    && !badge.contest_basis.iter().any(|key| session.contains(key))
            });
            self.cluster.badge_epoch = self.cluster.badge_epoch.wrapping_add(1);
            return;
        }
        self.cluster.badge_basis = BadgeBasis {
            version,
            contest,
            rules: self.config.cluster_spots.need.clone(),
            countries,
            bandplan: self.config.bandplan.clone(),
        };
        self.cluster.clear_badges();
    }

    fn cached_rating(&mut self, spot: &DxSpot) -> SpotRating {
        let key = badge_key(spot);
        if let Some(badge) = self.cluster.badge_cache.get(&key) {
            return badge.rating;
        }
        let mode = self.spot_mode(spot);
        let mode_name = mode.as_ref().map(SpotMode::log_mode);
        self.rate_and_keep(key, &spot.dx_call, &spot.band, mode_name)
    }

    /// Ocena stacji słyszanej przez program do emisji cyfrowych, z tej samej pamięci co odznaki
    /// spotów. `mode` to emisja podana przez ten program.
    pub(crate) fn station_rating(
        &mut self,
        call: &str,
        band: &str,
        mode: Option<&str>,
    ) -> SpotRating {
        self.refresh_badges();
        let mut hasher = DefaultHasher::new();
        ("heard station", call, band, mode).hash(&mut hasher);
        let key = hasher.finish();
        match self.cluster.badge_cache.get(&key) {
            Some(badge) => badge.rating,
            None => self.rate_and_keep(key, call, band, mode),
        }
    }

    fn rate_and_keep(
        &mut self,
        key: u64,
        call: &str,
        band: &str,
        mode: Option<&str>,
    ) -> SpotRating {
        let badge = self.assess_spot(call, band, mode);
        if self.cluster.badge_cache.len() >= BADGE_CACHE_LIMIT {
            self.cluster.badge_cache.clear();
        }
        let rating = badge.rating;
        self.cluster.badge_cache.insert(key, badge);
        self.cluster.statuses.computed += 1;
        rating
    }

    /// Ocena spotu (status i powód) z cache wspólnego dla tabeli klastra, panoramy pasma,
    /// panoramy SDR i wtyczek. Dopóki migawka dziennika nie jest wczytana, każdy spot jest
    /// zwykły. Gdy emisja jest nieznana, liczą się tylko kraj i pasmo.
    pub(crate) fn spot_rating(&mut self, spot: &DxSpot) -> SpotRating {
        self.refresh_badges();
        self.cached_rating(spot)
    }

    /// Filtr statusu obowiązujący teraz: w zawodach filtr zawodów, a poza nimi do dyplomów. Bez
    /// wczytanych danych niczego nie ukrywa.
    pub(crate) fn active_status_filter(&self) -> SpotFilter {
        if self.contest_spots().is_some() {
            SpotFilter::Contest(ContestFilter::parse(&self.cluster.filter_contest))
        } else if self.shows_contest_statuses() {
            SpotFilter::NONE
        } else if self
            .cluster
            .needed
            .snapshot(&self.active_journal.id)
            .is_some()
        {
            SpotFilter::Award(StatusFilter::parse(&self.cluster.filter_status))
        } else {
            SpotFilter::NONE
        }
    }

    /// Ocena spotu na pozycji `index` listy z ostatniego [`Self::refresh_spot_statuses`]; gdy
    /// lista zmieniła się od tego czasu — zwykły spot do następnej klatki.
    pub(crate) fn listed_rating(&self, index: usize) -> SpotRating {
        let statuses = &self.cluster.statuses;
        let key = (self.cluster.spots.version(), self.cluster.badge_epoch);
        if statuses.key != Some(key) {
            return SpotRating::UNKNOWN;
        }
        let listed = statuses.list.get(index).copied();
        listed.unwrap_or(SpotRating::UNKNOWN)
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
        list.extend(spots.iter().map(|spot| self.cached_rating(spot)));
        self.cluster.spots = spots;
        self.cluster.statuses.list = list;
        self.cluster.statuses.key = Some(key);
        self.cluster.statuses.rebuilds += 1;
    }

    /// Referencje wszystkich spotów listy, w jej kolejności, w `cluster.awards.refs`.
    pub(crate) fn refresh_spot_refs(&mut self) {
        let loaded = self.log.pending_steps & steps::AWARDS == 0;
        let version = self.cluster.spots.version();
        let key = (version, self.log_view.log_revision, loaded);
        if self.cluster.awards.refs.key == Some(key) {
            return;
        }
        let awards = loaded.then(|| self.services.awards());
        let is_new = |award: &SpotAward| {
            let awards = awards.as_deref();
            awards.is_some_and(|awards| awards.is_new_reference(award.program, &award.reference))
        };
        let refs = |spot: &DxSpot| {
            let refs = SpotRefs::of(spot);
            refs.iter().map(|a| (a.clone(), is_new(a))).collect()
        };
        let list = self.cluster.spots.iter().map(refs).collect();
        drop(awards);
        self.cluster.awards.refs = SpotRefList {
            key: Some(key),
            list,
        };
    }

    /// Referencje spotu do podpowiedzi, po jednej w wierszu.
    pub(crate) fn reference_lines(&self, spot: &DxSpot) -> Vec<String> {
        let lang = self.gui.appearance.language;
        let refs = SpotRefs::of(spot);
        let new: Vec<&SpotAward> = self.new_references(refs.iter()).collect();
        refs.iter()
            .map(|award| reference_line(award, new.contains(&award), lang))
            .collect()
    }
}
