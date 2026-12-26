// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan trybu „Czas ręczny” (`v1.6.0` `2C`): przepisywanie zaległych QSO z papierowego dziennika.

use crate::cluster::telnet::DxSpot;
use crate::core::manual_time::{MomentIssue, QsoMoment, read_end, read_moment};
use crate::core::qso::QsoRecord;
use crate::gui::state::entry::MyAwardRefs;

/// Po tylu sekundach bez wpisu program raz przypomina o włączonym trybie.
pub const IDLE_SECS: i64 = 15 * 60;

/// To, za czym na żywo idzie formularz. W trybie ręcznym radio zmienia tylko ten zapas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveContext {
    pub band: String,
    pub mode: String,
    pub my_refs: MyAwardRefs,
}

/// Od czego zależy szukanie tego samego QSO w dzienniku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwinKey {
    pub call: String,
    pub band: String,
    pub mode: String,
    pub unix: i64,
    pub qsos: usize,
    pub qsos_version: u64,
}

/// Pola serii zaległych QSO.
#[derive(Debug, Clone)]
pub struct ManualEntry {
    pub date: String,
    pub time: String,
    /// Czas zakończenia; pusty zostaje pusty.
    pub end: String,
    /// Częstotliwość w MHz; nigdy z radia.
    pub freq: String,
    pub locator: String,
    /// Własna antena tej serii; bieżąca nigdy nie jest wpisywana sama.
    pub antenna: String,
    /// Operator chce dopisać QSO do trwającej sesji zawodów.
    pub to_contest: bool,
    /// Ostatnia poprawna chwila z pól; do niej odnosi się skrócony zapis.
    pub base: QsoMoment,
    /// Chwila poprzedniego QSO zapisanego w tej serii.
    pub previous: Option<QsoMoment>,
    pub live: LiveContext,
    pub active_at: i64,
    pub reminded: bool,
    /// Po włączeniu trybu fokus trafia raz w datę.
    pub focus_date: bool,
    pub twin_key: Option<TwinKey>,
    /// To samo QSO w dzienniku: data i czas do pokazania.
    pub twin: Option<String>,
}

impl ManualEntry {
    #[must_use]
    pub fn new(start: QsoMoment, locator: &str, live: LiveContext, now: i64) -> Self {
        Self {
            date: start.date_text(),
            time: start.time_text(),
            end: String::new(),
            freq: String::new(),
            locator: locator.trim().to_string(),
            antenna: String::new(),
            to_contest: false,
            base: start,
            previous: None,
            live,
            active_at: now,
            reminded: false,
            focus_date: true,
            twin_key: None,
            twin: None,
        }
    }

    /// Chwila z pól daty i czasu.
    pub fn moment(&self, now: i64) -> Result<QsoMoment, MomentIssue> {
        let moment = read_moment(&self.date, &self.time, self.base)?;
        if moment.is_future(now) {
            return Err(MomentIssue::Future);
        }
        Ok(moment)
    }

    /// Koniec QSO zaczętego w `start`.
    pub fn end_moment(&self, start: QsoMoment, now: i64) -> Result<Option<QsoMoment>, MomentIssue> {
        let end = read_end(&self.end, start)?;
        if end.is_some_and(|end| end.is_future(now)) {
            return Err(MomentIssue::Future);
        }
        Ok(end)
    }

    /// Wpisuje chwilę do pól w pełnym zapisie.
    pub fn set(&mut self, moment: QsoMoment) {
        self.base = moment;
        self.date = moment.date_text();
        self.time = moment.time_text();
    }

    /// Rozwija skrót po wyjściu z pola; błędny wpis zostaje do poprawienia.
    pub fn commit(&mut self) {
        if let Ok(moment) = read_moment(&self.date, &self.time, self.base) {
            self.set(moment);
        }
        if let Ok(Some(end)) = read_end(&self.end, self.base) {
            self.end = end.time_text();
        }
    }

    pub fn step(&mut self, minutes: i64) {
        self.commit();
        self.set(self.base.plus_minutes(minutes));
    }

    pub fn touch(&mut self, now: i64) {
        self.active_at = now;
        self.reminded = false;
    }

    /// Chwila wcześniejsza niż w poprzednim wpisie tego samego dnia: pytanie o następny dzień.
    #[must_use]
    pub fn asks_next_day(&self, moment: QsoMoment) -> Option<QsoMoment> {
        self.previous
            .filter(|previous| moment.is_before_on_same_day(*previous))
    }

    /// QSO zapisane: następne zaczyna od tej samej chwili. Koniec czyści formularz.
    pub fn saved(&mut self, moment: QsoMoment, now: i64) {
        self.set(moment);
        self.previous = Some(moment);
        self.touch(now);
    }
}

/// Czynność na żywo wybrana w trybie ręcznym; czeka na zgodę na powrót.
#[derive(Debug, Clone)]
pub enum LiveAction {
    Spot(Box<DxSpot>),
    Fldigi,
    /// Sam powrót: odpowiedź w WSJT-X nadaje, a okno zawodów miało znak z papieru, więc operator
    /// powtarza czynność świadomie.
    Again,
}

/// To samo QSO zapisane już w dzienniku: ta sama emisja i pasmo, czas w granicach kilku minut.
#[must_use]
pub fn twin_of<'a>(
    mut qsos: impl Iterator<Item = &'a QsoRecord>,
    moment: QsoMoment,
) -> Option<String> {
    let at = moment.unix();
    qsos.find_map(|qso| {
        let saved = QsoMoment::from_adif(&qso.qso_date, &qso.time_on)?;
        (saved.unix().abs_diff(at) <= crate::core::manual_time::TWIN_SECS.unsigned_abs())
            .then(|| format!("{} {}", saved.date_text(), saved.time_text()))
    })
}
