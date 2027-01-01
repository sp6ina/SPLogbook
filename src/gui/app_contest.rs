// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Sesja zawodów w aplikacji (STAGE-V140-S7): start i koniec, oznaczanie QSO,
//! punktacja ograniczona do sesji, ESM i makra F1..F8 w oknie zawodów.

use super::SpLogApp;
use crate::core::contest_session::{
    ContestSession, EsmStep, OperatingMode, default_sent_exchange, esm_step,
};
use crate::core::contest_stats::{MultKind, MultMatrix, Scoreboard, compute_mult_matrix};
use crate::core::database::DbHandle;
use crate::core::i18n::{Msg, key};
use crate::core::prefix::PrefixMatcher;
use crate::core::qso::QsoRecord;
use crate::core::station::CustomContest;
use crate::gui::state::contest::{ContestCache, ContestCacheKey, ContestQuestion, ContestUndo};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

fn now_utc_secs() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Dane do policzenia wyniku zawodów poza wątkiem klatki.
struct ScoreInput {
    key: ContestCacheKey,
    session: Option<ContestSession>,
    custom_contests: Vec<CustomContest>,
    own_call: String,
    mult_kind: MultKind,
    bands: Vec<String>,
    prefixes: Arc<PrefixMatcher>,
}

impl ScoreInput {
    fn calculate(self, db: &DbHandle) -> ContestCache {
        let mut session_qsos = self.session_qsos(db);
        // Tempo i kontrola duplikatów zakładają kolejność od najnowszego QSO.
        session_qsos
            .sort_by_key(|q| std::cmp::Reverse(crate::core::database::schema::chrono_key(q)));

        let bands: Vec<&str> = self.bands.iter().map(String::as_str).collect();
        let mult_matrix = if self.mult_kind == MultKind::None || bands.is_empty() {
            MultMatrix::default()
        } else {
            compute_mult_matrix(self.mult_kind, &bands, &session_qsos)
        };
        let mut band_counts = std::collections::HashMap::new();
        for qso in &session_qsos {
            *band_counts.entry(qso.band.clone()).or_insert(0) += 1;
        }
        let mut band_breakdown: Vec<_> = band_counts.into_iter().collect();
        band_breakdown.sort_by_key(|band| std::cmp::Reverse(band.1));

        ContestCache {
            scoreboard: self.score(&session_qsos),
            mult_matrix,
            band_breakdown,
            session_qsos,
            key: Some(self.key),
            ..ContestCache::default()
        }
    }

    /// Wynik obejmuje wyłącznie QSO sesji zawodów, nie cały dziennik: kandydaci z okna
    /// `chrono_utc` sesji przez pulę RO (`v1.5.0` #5), potem dokładny filtr sesji.
    fn session_qsos(&self, db: &DbHandle) -> Vec<QsoRecord> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let (from, to) = session.chrono_window();
        let journal = self.key.log_identity.clone();
        let candidates = db
            .read_blocking(move |db| db.qsos_in_chrono_window(&journal, from, to))
            .unwrap_or_else(|e| {
                log::warn!("contest session QSOs could not be read: {e}");
                Vec::new()
            });
        session.qsos(&candidates)
    }

    /// Wynik QSO sesji według reguł zawodów (IARU HF potrzebuje kontynentu korespondenta).
    fn score(&self, qsos: &[QsoRecord]) -> Scoreboard {
        let name = &self.key.contest_name;
        if name.eq_ignore_ascii_case("IARU HF Championship") {
            let continent = |call: &str| self.prefixes.lookup(call).map(|info| info.continent);
            let (points, mults, total) = crate::core::contest_rules::score_iaru_hf(
                qsos,
                self.key.my_itu_zone,
                &continent(&self.own_call).unwrap_or_default(),
                |q| continent(&q.callsign),
            );
            return Scoreboard {
                qsos: qsos.len() as u32,
                points,
                mults,
                total,
            };
        }
        crate::core::contest_stats::compute_scoreboard(
            name,
            &self.custom_contests,
            qsos,
            self.key.my_dxcc,
            self.key.my_cqzone,
        )
    }
}

/// Klucz pasma w osobnej numeracji pasm.
fn serial_band(band: &str) -> String {
    crate::core::bandplan::band_key(band.trim()).to_string()
}

impl SpLogApp {
    /// Aktywna (niezakończona) sesja zawodów aktywnego dziennika (H-16).
    pub fn active_contest_session(&self) -> Option<&ContestSession> {
        self.contest
            .session
            .as_ref()
            .filter(|s| s.is_active() && s.belongs_to(&self.active_journal.id))
    }

    /// Kraj własnej stacji w punktacji i statusach zawodów; nieznany znak liczy się jak polski.
    pub(crate) fn own_contest_dxcc(&self) -> u32 {
        let own = self
            .services
            .prefix_matcher
            .lookup(&self.config.station.callsign);
        own.map(|info| info.dxcc)
            .filter(|dxcc| *dxcc > 0)
            .unwrap_or(269)
    }

    /// Rozpoczyna sesję wybranych zawodów. Numeracja zaczyna się od 001.
    pub fn start_contest_session(&mut self) {
        let sent = default_sent_exchange(
            &self.contest.name,
            self.own_contest_dxcc(),
            self.config.station.cq_zone,
            self.config.station.itu_zone,
        );
        let mut session = ContestSession::start(
            &self.contest.name,
            &self.active_journal.id,
            sent,
            now_utc_secs(),
        );
        if let Some(previous) = &self.contest.session {
            // Kategorie zgłoszenia zwykle się nie zmieniają między zawodami.
            session.categories = previous.categories.clone();
            session.mode = previous.mode;
            session.esm = previous.esm;
        }
        self.contest.stx = 1;
        self.contest.question = None;
        self.contest.undo = None;
        self.contest.serials_from_log = false;
        self.contest.numbered_per_band = Some(session.numbers_per_band());
        let name = session.contest_name.clone();
        self.contest.session = Some(session);
        self.contest.invalidate_score();
        self.say(Msg::new(key::CONTEST_SESSION_STARTED).arg("name", name));
        self.save_station_config();
    }

    /// Kończy sesję; jej QSO dalej liczą się do wyniku i eksportu.
    pub fn end_contest_session(&mut self) {
        if let Some(session) = self.contest.session.as_mut()
            && session.ended_at.is_none()
        {
            session.ended_at = Some(now_utc_secs());
            self.contest.invalidate_score();
            self.save_station_config();
        }
    }

    /// Wznawia zakończoną sesję (np. po przerwie w zawodach wielodniowych).
    pub fn resume_contest_session(&mut self) {
        if let Some(session) = self.contest.session.as_mut() {
            session.ended_at = None;
            self.contest.invalidate_score();
            self.save_station_config();
        }
    }

    /// Oznacza zapisywane QSO identyfikatorem zawodów i wymianą nadaną, jeśli trwa sesja.
    /// Zwraca `true`, gdy QSO zużywa numer kolejny.
    pub fn tag_contest_qso(&self, qso: &mut QsoRecord) -> bool {
        match self.active_contest_session() {
            Some(session) => {
                session.tag(qso, self.next_serial(&qso.band));
                session.uses_serial()
            }
            None => false,
        }
    }

    /// Następny numer kolejny na paśmie `band`; numeracja jest osobna dla pasm tylko tam, gdzie
    /// wymaga tego regulamin.
    pub(crate) fn next_serial(&self, band: &str) -> u32 {
        let session = self.active_contest_session();
        if let Some(session) = session.filter(|_| self.contest.serials_from_log) {
            return self.serial_from_log(session, band);
        }
        match session.filter(|session| session.numbers_per_band()) {
            Some(session) => {
                let used = session.band_serials.get(&serial_band(band));
                used.copied().unwrap_or(1)
            }
            None => self.contest.stx,
        }
    }

    /// Numer po zmianie sposobu numerowania: następny po największym w QSO sesji. Dopóki nie są
    /// wczytane, następny po największym, jaki program pamięta: numer może przeskoczyć, ale się
    /// nie powtórzy.
    fn serial_from_log(&self, session: &ContestSession, band: &str) -> u32 {
        let per_band = session.numbers_per_band();
        if let Some(qsos) = self.contest_session_qsos() {
            let last = qsos.last_serial(per_band.then_some(band));
            return last.map_or(1, |last| last.saturating_add(1));
        }
        let bands = session.band_serials.values().copied();
        bands.fold(self.contest.stx, u32::max)
    }

    /// Operator zmienił sesję w oknie zawodów: kategorię, wymianę albo tryb pracy.
    pub(crate) fn contest_session_changed(&mut self) {
        if let Some(session) = &self.contest.session {
            let per_band = session.numbers_per_band();
            let was = self.contest.numbered_per_band.replace(per_band);
            self.contest.serials_from_log |= was.is_some_and(|was| was != per_band);
        }
        self.save_station_config();
    }

    /// Przepisuje numery z QSO sesji do liczników, gdy tylko są wczytane.
    fn settle_serials(&mut self) {
        if !self.contest.serials_from_log {
            return;
        }
        let Some(qsos) = self.contest_session_qsos().cloned() else {
            return;
        };
        let next = |last: Option<u32>| last.map_or(1, |last| last.saturating_add(1));
        let Some(session) = self.contest.session.as_mut() else {
            return;
        };
        if session.numbers_per_band() {
            session.band_serials = qsos
                .last_serials()
                .into_iter()
                .map(|(band, last)| (serial_band(&band), next(Some(last))))
                .collect();
        } else {
            self.contest.stx = next(qsos.last_serial(None));
            session.band_serials.clear();
        }
        self.contest.serials_from_log = false;
    }

    /// Po zapisaniu QSO z numerem kolejnym na paśmie `band`.
    pub(crate) fn use_serial(&mut self, band: &str) {
        let next = self.next_serial(band).saturating_add(1);
        self.settle_serials();
        // Nowe QSO ma już numer z nowej numeracji; cofnięcie zerowania powtórzyłoby numery.
        if matches!(self.contest.undo, Some(ContestUndo::Numbering(..))) {
            self.contest.undo = None;
        }
        let session = self.contest.session.as_mut();
        match session.filter(|session| session.numbers_per_band()) {
            Some(session) => {
                session.band_serials.insert(serial_band(band), next);
            }
            None => self.contest.stx = next,
        }
    }

    /// Wykonuje czynność, którą operator potwierdził w oknie zawodów.
    pub(crate) fn confirm_contest_question(&mut self) {
        match self.contest.question.take() {
            Some(ContestQuestion::ResetNumbering) => {
                let session = self.contest.session.as_mut();
                let bands = session.map(|session| std::mem::take(&mut session.band_serials));
                let undo = ContestUndo::Numbering(self.contest.stx, bands.unwrap_or_default());
                self.contest.undo = Some(undo);
                self.contest.stx = 1;
                self.contest.serials_from_log = false;
            }
            Some(ContestQuestion::DeleteCustom(index, name)) => {
                let contests = &mut self.config.custom_contests;
                // Lista mogła się zmienić, zanim operator odpowiedział: wtedy tylko jedyny wpis o
                // tej nazwie jest na pewno tym, o który pytał program.
                let named = |at: &usize| contests.get(*at).is_some_and(|c| c.name == name);
                let all: Vec<usize> = (0..contests.len()).filter(named).collect();
                let index = match all.as_slice() {
                    _ if all.contains(&index) => index,
                    [only] => *only,
                    _ => return,
                };
                let removed = contests[index].clone();
                let edited = self.contest.custom_edit_idx;
                self.contest.custom_edit_idx =
                    crate::gui::contest::remove_custom_contest(contests, edited, index);
                if edited == Some(index) {
                    self.contest.custom_draft = crate::core::station::CustomContest::default();
                }
                self.contest.undo = Some(ContestUndo::Custom(index, removed));
                self.contest.invalidate_score();
            }
            None => return,
        }
        self.save_station_config();
    }

    /// Cofa ostatnie zerowanie numerów albo usunięcie własnych zawodów.
    pub(crate) fn undo_contest_change(&mut self) {
        match self.contest.undo.take() {
            Some(ContestUndo::Numbering(stx, bands)) => {
                self.contest.stx = stx;
                if let Some(session) = self.contest.session.as_mut() {
                    session.band_serials = bands;
                }
            }
            Some(ContestUndo::Custom(index, contest)) => {
                let contests = &mut self.config.custom_contests;
                let index = index.min(contests.len());
                contests.insert(index, contest);
                if let Some(edited) = self.contest.custom_edit_idx.as_mut() {
                    *edited += usize::from(*edited >= index);
                }
                self.contest.invalidate_score();
            }
            None => return,
        }
        self.save_station_config();
    }

    /// Wynik dla okna zawodów w `contest.cache`. Odczyt sesji i punktację robi wątek tła, najwyżej
    /// jeden naraz; do tego czasu zostaje poprzedni wynik **tej samej** sesji, a innej — żaden.
    pub(crate) fn refresh_contest_score(
        &mut self,
        key: ContestCacheKey,
        mult_kind: MultKind,
        bands: &[String],
    ) {
        match self.contest.calculation.as_ref().map(Receiver::try_recv) {
            Some(Ok(calculated)) => {
                self.contest.cache = calculated;
                self.contest.calculation = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.contest.calculation = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let known = self.contest.cache.key.as_ref();
        if known == Some(&key) {
            return;
        }
        if !known.is_some_and(|known| known.same_session(&key)) {
            self.contest.cache = ContestCache::default();
        }
        if self.contest.calculation.is_some() {
            return;
        }
        let input = ScoreInput {
            key,
            session: self.contest.session.clone(),
            custom_contests: self.config.custom_contests.clone(),
            own_call: self.config.station.callsign.clone(),
            mult_kind,
            bands: bands.to_vec(),
            prefixes: Arc::clone(&self.services.prefix_matcher),
        };
        let (db, wake) = (self.services.db.clone(), self.repaint_waker());
        let (sender, receiver) = sync_channel(1);
        let worker = std::thread::Builder::new().name("contest-score".to_string());
        let spawned = worker.spawn(move || {
            if sender.send(input.calculate(&db)).is_ok() {
                wake();
            }
        });
        match spawned {
            Ok(_) => self.contest.calculation = Some(receiver),
            Err(e) => log::warn!("contest score could not be calculated: {e}"),
        }
    }

    /// Makro F1..F8 z okna zawodów.
    pub fn contest_macro(&mut self, index: usize) {
        self.contest.history.sent_to = self.entry.callsign.trim().to_uppercase();
        if let Some(text) = self.cw.macros.get(index).cloned() {
            self.transmit_cw_macro(&text);
        }
    }

    /// Enter w oknie zawodów. Z ESM i podłączonym kluczem nadaje makro właściwe dla etapu
    /// łączności; zwraca `true`, gdy QSO ma zostać zapisane.
    pub fn contest_enter(&mut self) -> bool {
        let Some(session) = self.active_contest_session() else {
            return true;
        };
        if !session.esm || !self.gui.dialogs.cw_terminal_dialog.is_connected() {
            return true;
        }
        let mode = session.mode;
        let has_call = !self.entry.callsign.trim().is_empty();
        // Wymiana z historii nie jest odebrana, dopóki tej stacji niczego nie nadano.
        let has_exchange = !self.entry.exchange.trim().is_empty() && !self.is_only_expected();
        match esm_step(mode, has_call, has_exchange) {
            EsmStep::Nothing => false,
            EsmStep::Send(index) => {
                self.contest_macro(index);
                false
            }
            EsmStep::SendThenExchange(index) => {
                self.contest_macro(index);
                self.contest.focus_exchange_requested = true;
                false
            }
            EsmStep::SendThenLog(index) => {
                self.contest_macro(index);
                true
            }
        }
    }

    /// Przełącza tryb pracy Run ↔ S&P sesji aktywnego dziennika i zapisuje konfigurację —
    /// tak samo jak przyciski RUN/S&P w oknie zawodów (audyt LOW-02). Sesja innego dziennika
    /// nie jest zmieniana.
    pub fn toggle_contest_mode(&mut self) {
        let journal_id = &self.active_journal.id;
        let session = self.contest.session.as_ref();
        let Some(session) = session.filter(|s| s.belongs_to(journal_id)) else {
            return;
        };
        self.set_contest_mode(match session.mode {
            OperatingMode::Run => OperatingMode::SearchAndPounce,
            OperatingMode::SearchAndPounce => OperatingMode::Run,
        });
    }

    /// Ustawia tryb Run albo S&P sesji bieżącego dziennika.
    pub(crate) fn set_contest_mode(&mut self, mode: OperatingMode) {
        let journal_id = self.active_journal.id.clone();
        if let Some(session) = self
            .contest
            .session
            .as_mut()
            .filter(|s| s.belongs_to(&journal_id))
        {
            session.mode = mode;
            self.save_station_config();
        }
    }
}
