// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Reguły alertów spotów (`v1.6.0` #1, `1D`).
//!
//! Czysta logika — bez GUI, sieci i zegara (czas podaje wywołujący):
//!
//! * [`rule`] — reguła w postaci zapisywanej w konfiguracji i zestaw startowy;
//! * [`Condition::check`] — czy spot ([`AlertFacts`]) spełnia warunek; tej samej funkcji używa
//!   alert i podgląd reguły;
//! * [`engine`] — ochrona przed zalewem, cisza i historia.
//!
//! Alert niczego nie robi z radiem: nie stroi, nie obraca anteny i nie nadaje.

pub mod engine;
pub mod rule;

pub use engine::{AlertEngine, AlertRecord, Moment, Outcome, Silence};
pub use rule::{
    AgCondition, AlertAction, AlertConditions, AlertRule, AlertSound, Continent, LotwCondition,
    QuietHours, RuleProblem, SpotAlertSettings, StarterRule, StoredRule,
};

use crate::cluster::aggregator::{SpotSource, SpotSources};
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_info::SpotCategory;
use crate::core::contest_spot::ContestNeed;
use crate::core::eqsl_ag::AgMember;
use crate::core::lotw_users::LotwUser;
use crate::core::spot_need::SpotNeed;
use jiff::civil::Date;

/// Zgłoszenie starsze niż tyle sekund nie alarmuje.
pub const MAX_REPORT_AGE_SECS: i64 = 10 * 60;
/// O tyle minut zegar zgłaszającego może się spieszyć.
const CLOCK_AHEAD_MINUTES: i64 = 15;
const DAY_MINUTES: i64 = 24 * 60;

/// Kto zgłosił stację.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reporter {
    pub call: String,
    pub continent: Option<Continent>,
    /// Odległość od stacji operatora, tylko dla skimmera.
    pub skimmer_km: Option<u32>,
    pub snr_db: Option<i16>,
}

/// Wszystko, co o spocie wiedzą reguły. Pole bez danych to `None`: warunek, który go potrzebuje,
/// jest wtedy niespełniony.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertFacts<'a> {
    /// Znak wielkimi literami.
    pub call: &'a str,
    pub band: &'a str,
    pub mode: Option<SpotCategory>,
    pub need: SpotNeed,
    /// Tylko w trwającej sesji zawodów.
    pub contest: Option<ContestNeed>,
    pub dxcc: Option<u32>,
    pub continent: Option<Continent>,
    pub sources: SpotSources,
    /// Zgłoszenie człowieka jest wśród scalonych.
    pub human: bool,
    pub reports: u32,
    pub reporters: Vec<Reporter>,
    pub comment: &'a str,
    pub pota: bool,
    pub sota: bool,
    pub wwff: bool,
    pub lotw: Option<LotwUser>,
    pub eqsl_ag: Option<AgMember>,
    /// Ktoś inny zgłosił znak operatora.
    pub own_call: bool,
    /// Stacja woła operatora.
    pub calls_me: bool,
    /// Dzisiejszy dzień UTC.
    pub today: Date,
}

/// Warunek reguły.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Need,
    Contest,
    Calls,
    ExcludedCalls,
    Bands,
    Modes,
    Countries,
    Continents,
    Sources,
    HumansOnly,
    MinReports,
    SpotterContinents,
    SkimmerDistance,
    Comment,
    Awards,
    Lotw,
    EqslAg,
    OwnCall,
    CallsMe,
}

impl Condition {
    /// Wszystkie warunki w kolejności okna reguł.
    pub const ALL: [Self; 19] = [
        Self::Need,
        Self::Contest,
        Self::Calls,
        Self::ExcludedCalls,
        Self::Bands,
        Self::Modes,
        Self::Countries,
        Self::Continents,
        Self::Sources,
        Self::HumansOnly,
        Self::MinReports,
        Self::SpotterContinents,
        Self::SkimmerDistance,
        Self::Comment,
        Self::Awards,
        Self::Lotw,
        Self::EqslAg,
        Self::OwnCall,
        Self::CallsMe,
    ];

    /// Czy warunek coś ogranicza.
    #[must_use]
    pub fn is_set(self, when: &AlertConditions) -> bool {
        match self {
            Self::Need => !when.needs.is_empty(),
            Self::Contest => !when.contest.is_empty(),
            Self::Calls => !when.calls.is_empty(),
            Self::ExcludedCalls => !when.excluded_calls.is_empty(),
            Self::Bands => !when.bands.is_empty(),
            Self::Modes => !when.modes.is_empty(),
            Self::Countries => !when.countries.is_empty(),
            Self::Continents => !when.continents.is_empty(),
            Self::Sources => !when.sources.is_empty(),
            Self::HumansOnly => when.humans_only,
            Self::MinReports => when.min_reports.is_some_and(|least| least > 1),
            Self::SpotterContinents => !when.spotter_continents.is_empty(),
            Self::SkimmerDistance => when.max_skimmer_km.is_some(),
            Self::Comment => !when.comment.trim().is_empty(),
            Self::Awards => !when.awards.is_empty(),
            Self::Lotw => when.lotw.is_some(),
            Self::EqslAg => when.eqsl_ag.is_some(),
            Self::OwnCall => when.own_call,
            Self::CallsMe => when.calls_me,
        }
    }

    /// Czy spot spełnia warunek; nieustawiony jest zawsze spełniony. Wyjątek to źródło: bez
    /// wyboru nie wystarczy dekod WSJT-X ani własny spot operatora.
    #[must_use]
    pub fn check(self, when: &AlertConditions, spot: &AlertFacts<'_>) -> bool {
        // „Stacja woła mnie” wie tylko dekod, więc taka reguła przyjmuje go bez wyboru źródła.
        if self == Self::Sources && when.sources.is_empty() && !when.calls_me {
            let automatic = [SpotSource::Wsjtx, SpotSource::Local];
            return spot
                .sources
                .iter()
                .any(|source| !automatic.contains(&source));
        }
        if !self.is_set(when) {
            return true;
        }
        match self {
            Self::Need => when.needs.contains(&spot.need),
            Self::Contest => spot
                .contest
                .is_some_and(|need| when.contest.contains(&need)),
            Self::Calls => when.calls.iter().any(|call| matches_call(call, spot.call)),
            Self::ExcludedCalls => !when
                .excluded_calls
                .iter()
                .any(|call| matches_call(call, spot.call)),
            Self::Bands => when
                .bands
                .iter()
                .any(|band| band.trim().eq_ignore_ascii_case(spot.band)),
            Self::Modes => spot.mode.is_some_and(|mode| when.modes.contains(&mode)),
            Self::Countries => spot.dxcc.is_some_and(|dxcc| when.countries.contains(&dxcc)),
            Self::Continents => spot
                .continent
                .is_some_and(|continent| when.continents.contains(&continent)),
            Self::Sources => when
                .sources
                .iter()
                .any(|source| *source != SpotSource::Local && spot.sources.contains(*source)),
            Self::HumansOnly => spot.human,
            Self::MinReports => when.min_reports.is_none_or(|least| spot.reports >= least),
            Self::SpotterContinents => spot.reporters.iter().any(|reporter| {
                reporter
                    .continent
                    .is_some_and(|continent| when.spotter_continents.contains(&continent))
            }),
            Self::SkimmerDistance => {
                let nearest = spot.reporters.iter().filter_map(|by| by.skimmer_km).min();
                nearest
                    .zip(when.max_skimmer_km)
                    .is_some_and(|(km, max)| km <= max)
            }
            Self::Comment => contains_ignoring_case(spot.comment, when.comment.trim()),
            Self::Awards => when.awards.iter().any(|program| match program {
                AwardProgram::Pota => spot.pota,
                AwardProgram::Sota => spot.sota,
                AwardProgram::Wwff => spot.wwff,
            }),
            Self::Lotw => when.lotw.zip(spot.lotw).is_some_and(|(wanted, user)| {
                let right_call = wanted.base_call || matches!(user, LotwUser::Exact(_));
                let days = (spot.today - user.last_upload()).get_days();
                right_call && i64::from(days) <= i64::from(wanted.max_days)
            }),
            Self::EqslAg => when
                .eqsl_ag
                .zip(spot.eqsl_ag)
                .is_some_and(|(wanted, member)| wanted.base_call || !member.base_call),
            Self::OwnCall => spot.own_call,
            Self::CallsMe => spot.calls_me,
        }
    }
}

impl AlertConditions {
    /// Czy spot spełnia wszystkie warunki.
    #[must_use]
    pub fn matches(&self, spot: &AlertFacts<'_>) -> bool {
        Condition::ALL
            .into_iter()
            .all(|condition| condition.check(self, spot))
    }

    /// Ustawione warunki.
    #[must_use]
    pub fn set_conditions(&self) -> Vec<Condition> {
        let all = Condition::ALL.into_iter();
        all.filter(|condition| condition.is_set(self)).collect()
    }

    /// Warunki, których spot nie spełnia (podgląd reguły).
    #[must_use]
    pub fn unmet(&self, spot: &AlertFacts<'_>) -> Vec<Condition> {
        Condition::ALL
            .into_iter()
            .filter(|condition| !condition.check(self, spot))
            .collect()
    }
}

fn contains_ignoring_case(text: &str, wanted: &str) -> bool {
    text.to_uppercase().contains(&wanted.to_uppercase())
}

/// Czy znak pasuje do wzoru: `*` to dowolny ciąg (także pusty), `?` to jeden znak. Wzór musi
/// objąć cały znak; wielkość liter się nie liczy.
#[must_use]
pub fn matches_call(pattern: &str, call: &str) -> bool {
    let (pattern, call) = (pattern.trim().as_bytes(), call.trim().as_bytes());
    if pattern.is_empty() {
        return false;
    }
    let (mut p, mut c) = (0, 0);
    // Miejsce ostatniej gwiazdki i znaku, od którego próbowano dopasować resztę wzoru.
    let mut star: Option<(usize, usize)> = None;
    while c < call.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, c));
                p += 1;
            }
            Some(wanted) if *wanted == b'?' || wanted.eq_ignore_ascii_case(&call[c]) => {
                p += 1;
                c += 1;
            }
            _ => {
                let Some((star_at, tried)) = star else {
                    return false;
                };
                star = Some((star_at, tried + 1));
                p = star_at + 1;
                c = tried + 1;
            }
        }
    }
    pattern[p..].iter().all(|rest| *rest == b'*')
}

/// Zgłoszenie, które właśnie przyszło; od scalonego wpisu listy różni się czasem i autorem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub source: SpotSource,
    pub by: Reporter,
    /// Czas z linii spotu (`HHMM`, UTC); pusty albo nieczytelny, gdy go nie ma.
    pub time_utc: String,
    /// Kiedy program odebrał zgłoszenie (s, UTC).
    pub received_at: i64,
    /// Wiersz historii, o którą program sam poprosił węzeł (`sh/dx`).
    pub history: bool,
    /// Dekod, w którym stacja woła operatora.
    pub calls_me: bool,
}

impl Report {
    /// Ile minut temu zgłoszono spot według jego czasu; `None` bez czytelnego czasu. Czas spotu
    /// nie ma daty, więc liczy się modulo doba, a do [`CLOCK_AHEAD_MINUTES`] w przyszłość to
    /// spieszący się zegar.
    fn age_minutes(&self, now: i64) -> Option<i64> {
        let digits = self.time_utc.trim().trim_end_matches(['Z', 'z']);
        if digits.len() < 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let hours: i64 = digits[..2].parse().ok().filter(|hours| *hours < 24)?;
        let minutes: i64 = digits[2..4].parse().ok().filter(|minutes| *minutes < 60)?;
        let now = now.div_euclid(60);
        let age = (now - hours * 60 - minutes).rem_euclid(DAY_MINUTES);
        Some(if age >= DAY_MINUTES - CLOCK_AHEAD_MINUTES {
            0
        } else {
            age
        })
    }

    /// Czy zgłoszenie jest na tyle świeże, że może alarmować: nie z historii węzła, najwyżej
    /// sprzed [`MAX_REPORT_AGE_SECS`] i nie sprzed połączenia z węzłem (`connected_at`).
    #[must_use]
    pub fn is_fresh(&self, now: i64, connected_at: Option<i64>) -> bool {
        if self.history || now - self.received_at > MAX_REPORT_AGE_SECS {
            return false;
        }
        let Some(age) = self.age_minutes(now) else {
            return true;
        };
        // Czas spotu ma dokładność do minuty.
        let from_node = matches!(self.source, SpotSource::Telnet | SpotSource::Rbn);
        let before_connecting = from_node
            && connected_at.is_some_and(|at| age > now.div_euclid(60) - at.div_euclid(60) + 1);
        age * 60 <= MAX_REPORT_AGE_SECS && !before_connecting
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
