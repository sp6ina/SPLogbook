// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Reguła alertu w postaci zapisywanej w konfiguracji.

use crate::cluster::aggregator::SpotSource;
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_info::SpotCategory;
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Language, key, tr};
use crate::core::spot_need::SpotNeed;
use serde::{Deserialize, Serialize};

/// Najwięcej reguł; dalsze z pliku są pokazywane, ale nie działają.
pub const MAX_RULES: usize = 50;
/// Najdłuższa nazwa reguły (znaki).
pub const MAX_NAME_CHARS: usize = 60;
/// Najdłuższy wzór znaku i szukany tekst komentarza (znaki).
pub const MAX_TEXT_CHARS: usize = 40;
/// Najwięcej pozycji w jednej liście reguły (znaki, pasma, kraje).
pub const MAX_LIST_ITEMS: usize = 500;
/// Najdłuższy odstęp powtórzeń (min).
pub const MAX_REPEAT_MINUTES: u32 = 24 * 60;
/// Domyślny odstęp powtórzeń (min).
pub const DEFAULT_REPEAT_MINUTES: u32 = 15;

/// Kontynent w zapisie ADIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Continent {
    Af,
    An,
    As,
    Eu,
    Na,
    Oc,
    Sa,
}

impl Continent {
    pub const ALL: [Self; 7] = [
        Self::Af,
        Self::An,
        Self::As,
        Self::Eu,
        Self::Na,
        Self::Oc,
        Self::Sa,
    ];

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Af => "AF",
            Self::An => "AN",
            Self::As => "AS",
            Self::Eu => "EU",
            Self::Na => "NA",
            Self::Oc => "OC",
            Self::Sa => "SA",
        }
    }

    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.trim();
        Self::ALL
            .into_iter()
            .find(|continent| continent.code().eq_ignore_ascii_case(code))
    }
}

/// Wbudowany dźwięk alertu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSound {
    /// Dwa tony w górę: dotychczasowy alert nowego kraju.
    TwoTones,
    ThreeTones,
    Rising,
    Low,
    Short,
}

impl AlertSound {
    pub const ALL: [Self; 5] = [
        Self::TwoTones,
        Self::ThreeTones,
        Self::Rising,
        Self::Low,
        Self::Short,
    ];
}

/// Warunek „użytkownik LoTW”.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LotwCondition {
    /// Ostatnie wysłanie najwyżej tyle dni temu.
    pub max_days: u32,
    /// Wystarczy, że do LoTW wysyła znak bez `/P`, `/M` itp.
    #[serde(default)]
    pub base_call: bool,
}

/// Warunek „stacja z eQSL AG”.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgCondition {
    /// Wystarczy, że AG ma znak bez `/P`, `/M` itp.
    #[serde(default)]
    pub base_call: bool,
}

/// Warunki reguły: wszystkie ustawione muszą być spełnione, a pusty nie ogranicza niczego.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AlertConditions {
    /// Status do dyplomów.
    pub needs: Vec<SpotNeed>,
    /// Status w zawodach; poza trwającą sesją niespełniony.
    pub contest: Vec<ContestNeed>,
    /// Wzory znaków z `*` i `?`.
    pub calls: Vec<String>,
    /// Wzory znaków, które nigdy nie alarmują.
    pub excluded_calls: Vec<String>,
    pub bands: Vec<String>,
    pub modes: Vec<SpotCategory>,
    /// Numery krajów DXCC.
    pub countries: Vec<u32>,
    pub continents: Vec<Continent>,
    /// Źródła spotu. Dekody WSJT-X alarmują tylko wtedy, gdy są tu wybrane.
    pub sources: Vec<SpotSource>,
    /// Stację zgłosił człowiek, a nie tylko automaty.
    pub humans_only: bool,
    /// Najmniejsza liczba niezależnych zgłoszeń.
    pub min_reports: Option<u32>,
    /// Kontynent zgłaszającego albo skimmera.
    pub spotter_continents: Vec<Continent>,
    /// Największa odległość skimmera od stacji operatora (km).
    pub max_skimmer_km: Option<u32>,
    /// Tekst w komentarzu, bez rozróżniania wielkości liter.
    pub comment: String,
    pub awards: Vec<AwardProgram>,
    pub lotw: Option<LotwCondition>,
    /// Ktoś inny zgłosił własny znak operatora.
    pub own_call: bool,
    /// Pole nieustawione nie trafia do pliku: starsza wersja programu, która go nie zna, nadal
    /// czyta regułę.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eqsl_ag: Option<AgCondition>,
    /// Stacja woła operatora (dekod WSJT-X / JTDX).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub calls_me: bool,
}

/// Co robi alert. Historia zapisuje się zawsze.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AlertAction {
    pub toast: bool,
    pub sound: Option<AlertSound>,
    /// Ta sama stacja na tym samym paśmie i tą samą klasą emisji nie alarmuje przez tyle minut.
    pub repeat_minutes: u32,
}

impl Default for AlertAction {
    fn default() -> Self {
        Self {
            toast: true,
            sound: None,
            repeat_minutes: DEFAULT_REPEAT_MINUTES,
        }
    }
}

/// Reguła z zestawu startowego. Bez własnej nazwy ma nazwę w języku programu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarterRule {
    NewCountry,
    BandOrSlot,
    UnconfirmedOnLotw,
    ContestMultiplier,
    WatchedCalls,
    OwnCall,
    CallsMe,
}

impl StarterRule {
    pub const ALL: [Self; 7] = [
        Self::NewCountry,
        Self::BandOrSlot,
        Self::UnconfirmedOnLotw,
        Self::ContestMultiplier,
        Self::WatchedCalls,
        Self::OwnCall,
        Self::CallsMe,
    ];

    #[must_use]
    pub fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::NewCountry => key::ALERTS_STARTER_NEW_COUNTRY,
                Self::BandOrSlot => key::ALERTS_STARTER_BAND_OR_SLOT,
                Self::UnconfirmedOnLotw => key::ALERTS_STARTER_UNCONFIRMED_LOTW,
                Self::ContestMultiplier => key::ALERTS_STARTER_MULTIPLIER,
                Self::WatchedCalls => key::ALERTS_STARTER_WATCHED,
                Self::OwnCall => key::ALERTS_STARTER_OWN_CALL,
                Self::CallsMe => key::ALERTS_STARTER_CALLS_ME,
            },
            lang,
        )
    }

    /// Reguła w postaci z zestawu. Włączony jest tylko nowy kraj.
    #[must_use]
    pub fn rule(self) -> AlertRule {
        let mut when = AlertConditions::default();
        match self {
            Self::NewCountry => when.needs = vec![SpotNeed::Atno],
            Self::BandOrSlot => when.needs = vec![SpotNeed::NewBand, SpotNeed::NewSlot],
            Self::UnconfirmedOnLotw => {
                when.needs = vec![SpotNeed::Unconfirmed];
                when.lotw = Some(LotwCondition {
                    max_days: 365,
                    base_call: false,
                });
            }
            Self::ContestMultiplier => {
                when.contest = vec![ContestNeed::DoubleMult, ContestNeed::Mult];
            }
            Self::WatchedCalls => {}
            Self::OwnCall => when.own_call = true,
            Self::CallsMe => when.calls_me = true,
        }
        let sound = match self {
            Self::NewCountry => Some(AlertSound::TwoTones),
            Self::CallsMe => Some(AlertSound::Rising),
            Self::ContestMultiplier | Self::WatchedCalls => Some(AlertSound::ThreeTones),
            Self::BandOrSlot | Self::UnconfirmedOnLotw | Self::OwnCall => None,
        };
        AlertRule {
            id: self as u32 + 1,
            name: String::new(),
            starter: Some(self),
            enabled: self == Self::NewCountry,
            when,
            action: AlertAction {
                sound,
                ..AlertAction::default()
            },
        }
    }
}

/// Reguła alertu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertRule {
    /// Numer reguły, stały po zmianie nazwy i kolejności.
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starter: Option<StarterRule>,
    pub enabled: bool,
    pub when: AlertConditions,
    pub action: AlertAction,
}

/// Dlaczego reguła nie działa, choć może być włączona.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleProblem {
    /// Zapisana przez nowszą wersję programu albo uszkodzona w pliku.
    Unreadable,
    /// Bez warunków pasowałby każdy spot.
    NoConditions,
    /// Za długie pole albo lista.
    TooLong,
    /// Reguła dalsza niż [`MAX_RULES`].
    OverLimit,
}

impl AlertRule {
    /// Własna nazwa albo nazwa z zestawu startowego.
    #[must_use]
    pub fn title(&self, lang: Language) -> String {
        match self.starter {
            Some(starter) if self.name.trim().is_empty() => starter.name(lang).to_string(),
            _ if self.name.trim().is_empty() => format!("#{}", self.id),
            _ => self.name.trim().to_string(),
        }
    }

    #[must_use]
    pub fn problem(&self) -> Option<RuleProblem> {
        let when = &self.when;
        let long = |text: &str, max| text.chars().count() > max;
        let calls = [&when.calls, &when.excluded_calls, &when.bands];
        if long(&self.name, MAX_NAME_CHARS)
            || long(&when.comment, MAX_TEXT_CHARS)
            || when.countries.len() > MAX_LIST_ITEMS
            || calls.iter().any(|list| {
                list.len() > MAX_LIST_ITEMS || list.iter().any(|item| long(item, MAX_TEXT_CHARS))
            })
        {
            return Some(RuleProblem::TooLong);
        }
        let narrows = super::Condition::ALL.into_iter().any(|condition| {
            condition.is_set(when) && condition != super::Condition::ExcludedCalls
        });
        (!narrows).then_some(RuleProblem::NoConditions)
    }
}

/// Reguła z pliku konfiguracji. Reguły, której ten program nie rozumie w całości (nowszy
/// warunek, uszkodzony zapis), nie wolno poszerzyć przez pominięcie warunku: nie działa, a jej
/// zapis zostaje bez zmian.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StoredRule {
    Known(Box<AlertRule>),
    Unreadable(serde_json::Value),
}

impl From<AlertRule> for StoredRule {
    fn from(rule: AlertRule) -> Self {
        Self::Known(Box::new(rule))
    }
}

impl StoredRule {
    /// Czy reguła ma ten numer; nieczytelna też może go mieć.
    fn has_id(&self, id: u32) -> bool {
        match self {
            Self::Known(rule) => rule.id == id,
            Self::Unreadable(value) => {
                value.get("id").and_then(serde_json::Value::as_u64) == Some(u64::from(id))
            }
        }
    }

    #[must_use]
    pub fn known(&self) -> Option<&AlertRule> {
        match self {
            Self::Known(rule) => Some(rule),
            Self::Unreadable(_) => None,
        }
    }

    pub fn known_mut(&mut self) -> Option<&mut AlertRule> {
        match self {
            Self::Known(rule) => Some(rule),
            Self::Unreadable(_) => None,
        }
    }

    #[must_use]
    pub fn title(&self, lang: Language) -> String {
        match self {
            Self::Known(rule) => rule.title(lang),
            Self::Unreadable(value) => value
                .get("name")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .map_or_else(
                    || tr(key::ALERTS_RULE_UNREADABLE_NAME, lang).to_string(),
                    |name| name.trim().chars().take(MAX_NAME_CHARS).collect(),
                ),
        }
    }
}

/// Godziny ciszy w czasie lokalnym (minuty od północy); mogą przechodzić przez północ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuietHours {
    pub enabled: bool,
    pub from: u16,
    pub to: u16,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            from: 22 * 60,
            to: 7 * 60,
        }
    }
}

impl QuietHours {
    /// Czy o tej minucie doby trwa cisza. Równy początek i koniec to cała doba.
    #[must_use]
    pub const fn contains(self, minute: u16) -> bool {
        if !self.enabled {
            return false;
        }
        if self.from < self.to {
            self.from <= minute && minute < self.to
        } else {
            self.from <= minute || minute < self.to
        }
    }
}

/// Ustawienia alertów spotów.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotAlertSettings {
    /// Reguły w kolejności operatora. Numery się nie powtarzają: powtórkami rządzi numer.
    #[serde(deserialize_with = "read_rules")]
    pub rules: Vec<StoredRule>,
    /// Dźwięki alertów wyciszone do odwołania.
    pub muted: bool,
    pub quiet_hours: QuietHours,
    /// Najwięcej dźwięków i dymków alertów w ciągu minuty.
    pub max_sounds: u32,
    pub max_toasts: u32,
}

/// Pierwszy numer nowej reguły. Niższe należą do zestawu startowego.
const FIRST_OWN_ID: u32 = 100;

fn free_id_in(rules: &[StoredRule]) -> u32 {
    let mut ids = FIRST_OWN_ID..u32::MAX;
    let free = ids.find(|id| !rules.iter().any(|rule| rule.has_id(*id)));
    free.unwrap_or(FIRST_OWN_ID)
}

/// Daje nowy numer każdej regule, której numer ma już reguła wcześniejsza albo nieczytelna.
/// Nieczytelne zostają bez zmian.
fn separate_ids(rules: &mut [StoredRule]) {
    for index in 0..rules.len() {
        let Some(id) = rules[index].known().map(|rule| rule.id) else {
            continue;
        };
        let taken = rules
            .iter()
            .enumerate()
            .any(|(other, rule)| (other < index || rule.known().is_none()) && rule.has_id(id));
        if taken {
            let free = free_id_in(rules);
            if let Some(rule) = rules[index].known_mut() {
                rule.id = free;
            }
        }
    }
}

/// Reguły z pliku; powtórzone numery są naprawiane.
fn read_rules<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<StoredRule>, D::Error> {
    let mut rules = Vec::<StoredRule>::deserialize(from)?;
    separate_ids(&mut rules);
    Ok(rules)
}

/// Dozwolony limit dźwięków i dymków na minutę.
pub const RATE_RANGE: std::ops::RangeInclusive<u32> = 1..=30;

impl Default for SpotAlertSettings {
    fn default() -> Self {
        Self {
            rules: StarterRule::ALL
                .into_iter()
                .map(|starter| starter.rule().into())
                .collect(),
            muted: false,
            quiet_hours: QuietHours::default(),
            max_sounds: 4,
            max_toasts: 6,
        }
    }
}

impl SpotAlertSettings {
    /// Dlaczego reguła na pozycji `index` nie działa.
    #[must_use]
    pub fn problem(&self, index: usize) -> Option<RuleProblem> {
        match self.rules.get(index)? {
            StoredRule::Unreadable(_) => Some(RuleProblem::Unreadable),
            StoredRule::Known(_) if index >= MAX_RULES => Some(RuleProblem::OverLimit),
            StoredRule::Known(rule) => rule.problem(),
        }
    }

    /// Reguły, które działają: włączone, poprawne i mieszczące się w limicie.
    pub fn active(&self) -> impl Iterator<Item = &AlertRule> {
        self.rules
            .iter()
            .take(MAX_RULES)
            .filter_map(StoredRule::known)
            .filter(|rule| rule.enabled && rule.problem().is_none())
    }

    /// Wolny numer nowej reguły.
    #[must_use]
    pub fn free_id(&self) -> u32 {
        free_id_in(&self.rules)
    }

    /// Czy na liście jest miejsce na jeszcze jedną regułę.
    #[must_use]
    pub fn has_room(&self) -> bool {
        self.rules.len() < MAX_RULES
    }

    /// Wstawia usuniętą regułę z powrotem i zwraca jej pozycję. Jej numer mogła w tym czasie dostać
    /// inna reguła.
    pub fn put_back(&mut self, index: usize, rule: StoredRule) -> usize {
        let index = index.min(self.rules.len());
        self.rules.insert(index, rule);
        separate_ids(&mut self.rules);
        index
    }

    /// Dodaje na końcu usunięte reguły zestawu startowego; pozostałe zostają bez zmian. Zwraca
    /// liczbę dodanych.
    pub fn restore_starters(&mut self) -> usize {
        let before = self.rules.len();
        for starter in StarterRule::ALL {
            let present = self
                .rules
                .iter()
                .filter_map(StoredRule::known)
                .any(|rule| rule.starter == Some(starter));
            if !present && self.has_room() {
                self.rules.push(starter.rule().into());
            }
        }
        separate_ids(&mut self.rules);
        self.rules.len() - before
    }
}
