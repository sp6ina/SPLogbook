// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Status spotu w zawodach (`v1.6.0` #1, `1C.3`): duplikat, nowe QSO, mnożnik — i skąd to
//! wiadomo.
//!
//! Czysta logika — bez GUI, sieci i zegara:
//!
//! * [`ContestScope`] to sesja zawodów, własna stacja i strefy krajów: wszystko, od czego poza
//!   dziennikiem zależy status;
//! * [`ContestSnapshot`] to QSO jednej sesji z kluczami duplikatów i mnożników;
//!   [`ContestSnapshot::apply`] nakłada zmianę rekordu, z wynikiem identycznym z wczytaniem od
//!   zera;
//! * [`ContestSnapshot::assess`] ocenia spot tymi samymi regułami co punktacja
//!   ([`qso_credit`], [`contest_dedup_key`]).
//!
//! Status „mnożnik” jest zawsze pewny. Wartości, których znak nie wyznacza (stan, DOK, strefa w
//! kraju z kilkoma strefami), dają najwyżej „możliwy mnożnik”.

use crate::core::contest_multipliers::is_outside_countries;
use crate::core::contest_rules::credit::{
    MultKey, MultType, QsoCredit, iaru_credit, iaru_dedup_key, is_accepted, mult_place, qso_credit,
};
use crate::core::contest_rules::{
    ContestId, ContestProfile, cabrillo_dedup_key, contest_dedup_key, find_rule,
    score_rule_verified, validate_band, validate_mode,
};
use crate::core::contest_session::ContestSession;
use crate::core::database::delta::QsoChange;
use crate::core::prefix::{CountryZones, PrefixInfo};
use crate::core::qso::QsoRecord;
use crate::core::spot_need::SnapshotMismatch;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Status spotu w zawodach, od najważniejszego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContestNeed {
    /// Co najmniej dwa nowe mnożniki (np. kraj i strefa w CQ WW).
    DoubleMult,
    Mult,
    /// Mnożnik zależy od wymiany, a jakaś jego wartość jest jeszcze do zdobycia.
    PossibleMult,
    /// QSO się liczy, ale nie daje nowego mnożnika.
    NewQso,
    /// Ta stacja jest już w sesji (według klucza duplikatu zawodów).
    Dupe,
    /// Pasmo, emisja albo stacja spoza zawodów.
    NotCounted,
}

/// Dlaczego spot się nie liczy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCounted {
    Band,
    Mode,
    /// Stacja nie daje punktów ani mnożnika.
    Station,
}

/// Dlaczego mnożnik jest tylko możliwy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertainty {
    /// Wartość podaje dopiero wymiana.
    ExchangeOnly,
    /// Kraj leży w kilku strefach.
    SeveralZones,
    /// Mnożnik liczy się osobno w CW i w SSB (WAG), a emisja spotu jest nieznana.
    UnknownMode,
}

/// Mnożnik, którego nie da się ustalić przed łącznością.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PossibleMult {
    pub kind: MultType,
    /// Najbardziej prawdopodobna wartość według znaku.
    pub guess: Option<String>,
    /// Strefy tego kraju, których na tym paśmie jeszcze brakuje.
    pub missing: Vec<String>,
    pub why: Uncertainty,
}

/// Ocena spotu z uzasadnieniem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContestAssessment {
    pub need: ContestNeed,
    /// Pewne nowe mnożniki.
    pub new_mults: Vec<MultKey>,
    pub possible: Vec<PossibleMult>,
    pub not_counted: Option<NotCounted>,
    /// `false` — zawody bez sprawdzonych reguł: znany jest tylko duplikat.
    pub rules_known: bool,
    /// Od czego zależy status ([`ContestSnapshot::apply`] podaje, co się zmieniło).
    pub depends_on: Box<[u64]>,
}

impl ContestAssessment {
    /// Skróty pewnych nowych mnożników: dwie stacje z tym samym mnożnikiem mają ten sam skrót.
    #[must_use]
    pub fn mult_keys(&self) -> [Option<u64>; 2] {
        let mut keys = self.new_mults.iter().map(hash_of);
        [keys.next(), keys.next()]
    }
}

/// Dane spotu do oceny.
#[derive(Debug, Clone, Copy)]
pub struct ContestSpot<'a> {
    pub call: &'a str,
    pub band: &'a str,
    /// `None` — emisja nieznana.
    pub mode: Option<&'a str>,
    /// Kraj z plików krajów.
    pub country: Option<&'a PrefixInfo>,
}

/// Własna stacja, według której liczą się punkty i mnożniki.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OwnStation {
    pub dxcc: u32,
    pub cq_zone: u8,
    pub itu_zone: u32,
    pub continent: String,
}

/// Według czego oceniać QSO sesji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    Contest(ContestId),
    IaruHf,
    /// Zawody własne albo bez sprawdzonych reguł: znak i pasmo, a przy znanej nazwie zawodów
    /// także grupa emisji (jak `detect_duplicate`).
    DupesOnly {
        by_mode: bool,
    },
}

/// Wszystko, od czego poza dziennikiem zależy ocena spotów w zawodach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContestScope {
    session: ContestSession,
    rules: Rules,
    own: OwnStation,
    zones: Arc<CountryZones>,
}

impl ContestScope {
    /// Zakres sesji `session`; `custom` — zawody własne operatora.
    #[must_use]
    pub fn new(
        session: &ContestSession,
        custom: bool,
        own: OwnStation,
        zones: Arc<CountryZones>,
    ) -> Self {
        let name = session.contest_name.as_str();
        let verified = !custom && score_rule_verified(name);
        let rules = match ContestId::parse_from_name(name) {
            Some(id) if verified => Rules::Contest(id),
            None if verified => Rules::IaruHf,
            _ => Rules::DupesOnly {
                by_mode: !custom && find_rule(name).is_some(),
            },
        };
        // Tylko to, co wyznacza QSO sesji: zmiana RUN/S&P albo wymiany nie wczytuje jej od nowa.
        let session = ContestSession {
            contest_name: session.contest_name.clone(),
            contest_id: session.contest_id.clone(),
            journal_id: session.journal_id.clone(),
            started_at: session.started_at,
            ended_at: session.ended_at,
            ..ContestSession::default()
        };
        Self {
            session,
            rules,
            own,
            zones,
        }
    }

    /// Czy zakres dotyczy sesji `session`.
    #[must_use]
    pub fn is_of(&self, session: &ContestSession) -> bool {
        let same = |s: &ContestSession| (s.started_at, s.ended_at);
        self.session.contest_id == session.contest_id
            && self.session.journal_id == session.journal_id
            && same(&self.session) == same(session)
    }

    #[must_use]
    pub fn session(&self) -> &ContestSession {
        &self.session
    }

    /// Klucz duplikatu; `None` — pasmo albo emisja spoza zawodów.
    fn dupe_key(&self, q: &QsoRecord) -> Option<String> {
        match self.rules {
            Rules::Contest(id) => {
                let profile = ContestProfile::for_id(id);
                is_accepted(&profile, q).then(|| contest_dedup_key(&profile, q))
            }
            Rules::IaruHf => iaru_dedup_key(q),
            Rules::DupesOnly { by_mode: true } => Some(cabrillo_dedup_key(q)),
            Rules::DupesOnly { by_mode: false } => {
                let call = q.callsign.trim().to_ascii_uppercase();
                Some(format!("{call}:{}", q.band.trim().to_ascii_lowercase()))
            }
        }
    }

    /// Czy klucz duplikatu zależy od emisji.
    fn dupes_by_mode(&self) -> bool {
        match self.rules {
            Rules::Contest(id) => matches!(
                id,
                ContestId::SpDx
                    | ContestId::Wag
                    | ContestId::UkrainianDx
                    | ContestId::EuHf
                    | ContestId::Helvetia
            ),
            Rules::IaruHf => true,
            Rules::DupesOnly { by_mode } => by_mode,
        }
    }

    fn credit(&self, q: &QsoRecord) -> Option<QsoCredit> {
        let own = &self.own;
        let mut credit = match self.rules {
            Rules::Contest(id) => qso_credit(id, own.dxcc, own.cq_zone, q),
            Rules::IaruHf => iaru_credit(own.itu_zone, &own.continent, q, || q.continent.clone()),
            Rules::DupesOnly { .. } => None,
        }?;
        for mult in &mut credit.mults {
            mult.band = mult.band.trim().to_ascii_lowercase();
        }
        Some(credit)
    }

    /// Pasmo albo emisja spoza zawodów. Nieznana emisja (`None`) niczego nie wyklucza.
    fn excluded(&self, band: &str, mode: Option<&str>) -> Option<NotCounted> {
        match self.rules {
            Rules::Contest(id) => {
                let profile = ContestProfile::for_id(id);
                if validate_band(&profile, band, None).is_err() {
                    return Some(NotCounted::Band);
                }
                let wrong = mode.is_some_and(|mode| validate_mode(&profile, mode).is_err());
                wrong.then_some(NotCounted::Mode)
            }
            Rules::IaruHf => {
                let accepts = |mode| iaru_dedup_key(&QsoRecord::new("", band, mode)).is_some();
                if !accepts("CW") {
                    return Some(NotCounted::Band);
                }
                mode.is_some_and(|mode| !accepts(mode))
                    .then_some(NotCounted::Mode)
            }
            Rules::DupesOnly { .. } => None,
        }
    }
}

/// Czy kontynent stacji jest znany: wprost albo ze strefy CQ.
fn has_continent(q: &QsoRecord) -> bool {
    let continent = q.continent.as_deref().unwrap_or_default().trim();
    let written = ["AF", "AN", "AS", "EU", "NA", "OC", "SA"];
    written.iter().any(|c| continent.eq_ignore_ascii_case(c))
        || q.cqz.is_some_and(|zone| (1..=40).contains(&zone))
}

#[cfg(test)]
thread_local! {
    /// Ile razy ten wątek policzył [`ContestSnapshot::contact_key`].
    pub(crate) static CONTACT_KEYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn station_hash(call: &str) -> u64 {
    hash_of(("station", call.trim().to_ascii_uppercase()))
}

/// Komplet wartości mnożnika `kind` na paśmie: zmienia się tylko z ostatnią brakującą wartością.
fn complete_hash(band: &str, kind: MultType) -> u64 {
    hash_of(("complete", band, kind))
}

/// Kolejność zaliczania powtórzeń, jak w punktacji.
type LogOrder = (String, String, Option<i64>);

/// QSO sesji z tym, co daje w zawodach.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Logged {
    order: LogOrder,
    call: String,
    dupe_key: Option<String>,
    credit: Option<QsoCredit>,
    dxcc: Option<u32>,
    /// Odebrana wymiana.
    received: Option<String>,
    /// Nadany numer kolejny i pasmo.
    sent: Option<(String, u32)>,
}

/// QSO jednej sesji zawodów, gotowe do oceny spotów.
#[derive(Debug, Clone, PartialEq)]
pub struct ContestSnapshot {
    scope: ContestScope,
    qsos: HashMap<i64, Logged>,
    /// QSO o tym samym kluczu duplikatu, od najwcześniejszego: liczy się pierwsze.
    dupes: HashMap<String, BTreeMap<LogOrder, i64>>,
    /// Zdobyte mnożniki i liczba QSO, które je dają.
    mults: HashMap<MultKey, u32>,
    /// Liczba różnych wartości mnożnika na paśmie.
    worked: HashMap<(String, MultType), usize>,
    /// QSO stacji według znaku.
    stations: HashMap<String, BTreeSet<i64>>,
}

impl ContestSnapshot {
    /// Migawka sesji z rekordów `qsos` (rekordy spoza sesji są pomijane).
    #[must_use]
    pub fn new(scope: ContestScope, qsos: &[QsoRecord]) -> Self {
        let mut snapshot = Self {
            scope,
            qsos: HashMap::new(),
            dupes: HashMap::new(),
            mults: HashMap::new(),
            worked: HashMap::new(),
            stations: HashMap::new(),
        };
        let mut touched = HashSet::new();
        for q in qsos {
            if let Some(id) = q.id.filter(|_| snapshot.scope.session.contains(q)) {
                snapshot.insert(id, q, &mut touched);
            }
            touched.clear();
        }
        snapshot
    }

    #[must_use]
    pub fn scope(&self) -> &ContestScope {
        &self.scope
    }

    /// Liczba QSO sesji.
    #[must_use]
    pub fn len(&self) -> usize {
        self.qsos.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.qsos.is_empty()
    }

    /// Nakłada zatwierdzoną zmianę rekordu i dopisuje do `touched`, od czego zależne statusy
    /// mogły się zmienić. `Ok(false)` — zmiana nie dotyczy sesji. Po błędzie migawka nie nadaje
    /// się do użycia.
    pub fn apply(
        &mut self,
        change: &QsoChange,
        touched: &mut HashSet<u64>,
    ) -> Result<bool, SnapshotMismatch> {
        let session = &self.scope.session;
        let before = change.before().filter(|q| session.contains(q));
        let after = change.after().filter(|q| session.contains(q));
        if let Some(q) = before {
            let id = q.id.ok_or(SnapshotMismatch)?;
            self.remove(id, touched)?;
        }
        if let Some(q) = after {
            let id = q.id.ok_or(SnapshotMismatch)?;
            if self.qsos.contains_key(&id) {
                return Err(SnapshotMismatch);
            }
            self.insert(id, q, touched);
        }
        Ok(before.is_some() || after.is_some())
    }

    fn insert(&mut self, id: i64, q: &QsoRecord, touched: &mut HashSet<u64>) {
        let received = q.srx_string.as_deref().map(str::trim);
        let logged = Logged {
            order: crate::core::cabrillo::canonical_qso_sort_key(q),
            call: q.callsign.trim().to_ascii_uppercase(),
            dupe_key: self.scope.dupe_key(q),
            credit: self.scope.credit(q),
            dxcc: q.dxcc,
            received: received.filter(|r| !r.is_empty()).map(str::to_string),
            sent: q.stx.map(|serial| (serial_band(&q.band), serial)),
        };
        touched.insert(station_hash(&logged.call));
        self.stations
            .entry(logged.call.clone())
            .or_default()
            .insert(id);
        let (key, order) = (logged.dupe_key.clone(), logged.order.clone());
        self.qsos.insert(id, logged);
        if let Some(key) = key {
            self.regroup(&key, touched, |group| {
                group.insert(order, id);
            });
        }
    }

    fn remove(&mut self, id: i64, touched: &mut HashSet<u64>) -> Result<(), SnapshotMismatch> {
        let logged = self.qsos.get(&id).ok_or(SnapshotMismatch)?.clone();
        touched.insert(station_hash(&logged.call));
        if let Some(ids) = self.stations.get_mut(&logged.call) {
            ids.remove(&id);
            if ids.is_empty() {
                self.stations.remove(&logged.call);
            }
        }
        if let Some(key) = &logged.dupe_key {
            self.regroup(key, touched, |group| {
                group.remove(&logged.order);
            });
        }
        self.qsos.remove(&id);
        Ok(())
    }

    /// Zmienia grupę powtórzeń i przenosi mnożniki, gdy zmieniło się QSO, które się liczy.
    fn regroup(
        &mut self,
        key: &str,
        touched: &mut HashSet<u64>,
        change: impl FnOnce(&mut BTreeMap<LogOrder, i64>),
    ) {
        let group = self.dupes.entry(key.to_string()).or_default();
        let before = group.values().next().copied();
        change(group);
        let after = group.values().next().copied();
        if group.is_empty() {
            self.dupes.remove(key);
        }
        if before != after {
            self.count(before, false, touched);
            self.count(after, true, touched);
        }
    }

    /// Dolicza albo odlicza mnożniki QSO `id`.
    fn count(&mut self, id: Option<i64>, add: bool, touched: &mut HashSet<u64>) {
        let logged = id.and_then(|id| self.qsos.get(&id));
        let credit = logged.and_then(|logged| logged.credit.clone());
        for mult in credit.into_iter().flat_map(|credit| credit.mults) {
            let count = self.mults.entry(mult.clone()).or_default();
            let was_worked = *count > 0;
            *count = if add {
                *count + 1
            } else {
                count.saturating_sub(1)
            };
            let is_worked = *count > 0;
            if !is_worked {
                self.mults.remove(&mult);
            }
            if was_worked == is_worked {
                continue;
            }
            touched.insert(hash_of(&mult));
            let class = (mult.band, mult.kind);
            let worked = self.worked.entry(class.clone()).or_default();
            let total = mult.kind.total();
            let was_complete = total.is_some_and(|total| *worked >= total);
            *worked = if is_worked {
                *worked + 1
            } else {
                worked.saturating_sub(1)
            };
            let is_complete = total.is_some_and(|total| *worked >= total);
            if *worked == 0 {
                self.worked.remove(&class);
            }
            if was_complete != is_complete {
                touched.insert(complete_hash(&class.0, class.1));
            }
        }
    }

    /// Czy stacja jest już w sesji. Bez znanej emisji — tylko gdy klucz zawodów od niej nie
    /// zależy.
    #[must_use]
    pub fn is_dupe(&self, call: &str, band: &str, mode: Option<&str>) -> bool {
        let q = QsoRecord::new(call.trim(), band, mode.unwrap_or_default());
        self.scope.excluded(band, mode).is_none() && self.is_worked(&q, mode.is_some())
    }

    /// Największy nadany numer kolejny; `band` ogranicza go do pasma.
    #[must_use]
    pub fn last_serial(&self, band: Option<&str>) -> Option<u32> {
        let band = band.map(serial_band);
        let sent = self.qsos.values().filter_map(|logged| logged.sent.as_ref());
        sent.filter(|(on, _)| band.as_ref().is_none_or(|band| band == on))
            .map(|(_, serial)| *serial)
            .max()
    }

    /// Największy nadany numer kolejny każdego pasma.
    #[must_use]
    pub fn last_serials(&self) -> BTreeMap<String, u32> {
        let mut last = BTreeMap::new();
        for (band, serial) in self.qsos.values().filter_map(|logged| logged.sent.as_ref()) {
            let known: &mut u32 = last.entry(band.clone()).or_default();
            *known = (*known).max(*serial);
        }
        last
    }

    /// Wspólny skrót spotów, które są jedną łącznością do zrobienia.
    #[must_use]
    pub fn contact_key(&self, call: &str, band: &str, mode: Option<&str>) -> u64 {
        #[cfg(test)]
        CONTACT_KEYS.set(CONTACT_KEYS.get() + 1);
        let q = QsoRecord::new(call.trim(), band, mode.unwrap_or_default());
        let key = self.scope.dupe_key(&q);
        hash_of(key.unwrap_or_else(|| format!("{}:{band}", call.trim())))
    }

    fn is_worked(&self, q: &QsoRecord, mode_known: bool) -> bool {
        if !mode_known && self.scope.dupes_by_mode() {
            return false;
        }
        let key = match self.scope.rules {
            // Bez sprawdzania emisji, bo może być nieznana.
            Rules::Contest(id) => Some(contest_dedup_key(&ContestProfile::for_id(id), q)),
            _ => self.scope.dupe_key(q),
        };
        key.is_some_and(|key| self.dupes.contains_key(&key))
    }

    /// Ocena spotu.
    #[must_use]
    pub fn assess(&self, spot: &ContestSpot<'_>) -> ContestAssessment {
        let mut result = Assessment::new(self, spot.call);
        if let Some(reason) = self.scope.excluded(spot.band, spot.mode) {
            return result.not_counted(reason);
        }
        let mut q = QsoRecord::new(spot.call.trim(), spot.band, spot.mode.unwrap_or_default());
        if self.is_worked(&q, spot.mode.is_some()) {
            return result.finish(ContestNeed::Dupe);
        }
        if matches!(self.scope.rules, Rules::DupesOnly { .. }) {
            return result.finish(ContestNeed::NewQso);
        }

        // Stacja na morzu albo w powietrzu nie należy do kraju swojego znaku: jego dane mówią
        // tylko, czy punktacja zaliczy QSO.
        let mobile = is_outside_countries(&q.callsign);
        if let Some(country) = spot.country {
            q.dxcc = Some(country.dxcc).filter(|dxcc| *dxcc > 0);
            q.continent = Some(country.continent.clone()).filter(|c| !c.is_empty());
        }
        let country = spot.country.filter(|_| !mobile);
        if let Some(country) = country {
            q.cqz = Some(country.cqz);
            q.ituz = Some(country.ituz);
        }
        let prefix = country.map_or("", |country| country.arrl_prefix.as_str());
        // Co ta stacja podała już w tej sesji, jest pewne: wymiana nie zmienia się w zawodach.
        let received = self.received_from(&q.callsign);
        let mut zone_received = false;
        if let Some(logged) = received {
            q.srx_string.clone_from(&logged.received);
            q.dxcc = logged.dxcc.filter(|dxcc| *dxcc > 0).or(q.dxcc);
            if let Some(zone) = logged.zone_received() {
                zone_received = true;
                q.cqz = Some(zone);
            }
        }
        if self.scope.rules == Rules::IaruHf {
            return self.assess_iaru(result, &mut q, prefix);
        }

        // Bez miejsca pracy stacji nie ma mnożnika, który od niego zależy.
        let located = !mobile && (country.is_some() || q.dxcc.is_some());
        let Some(credit) = self.scope.credit(&q) else {
            if q.dxcc.is_none() {
                // Nieznany kraj: nie wiadomo, czy stacja się liczy.
                return result.finish(ContestNeed::NewQso);
            }
            return result.not_counted(NotCounted::Station);
        };
        let zones = &self.scope.zones;
        let any_mode = spot.mode.is_none() && self.scope.rules == Rules::Contest(ContestId::Wag);
        for mult in credit.mults {
            if mult.kind == MultType::Country && !located {
                continue;
            }
            if any_mode {
                result.in_any_mode(mult, &q.band);
                continue;
            }
            let zone = q.cqz.unwrap_or_default();
            let certain = mult.kind != MultType::CqZone
                || zone_received
                || zones.is_only_cq_zone(prefix, zone);
            if certain {
                result.certain(mult);
            } else {
                result.one_of(&mult, zones.cq(prefix), Uncertainty::SeveralZones);
            }
        }
        for kind in credit.awaited {
            let known = match kind {
                MultType::CqZone | MultType::ItuZone | MultType::IaruHq | MultType::Prefix => true,
                // Punktacja uznaje nierozpoznany kontynent za Europę.
                MultType::LicenceYear => located && has_continent(&q),
                _ => located,
            };
            if known {
                let place = match self.scope.rules {
                    Rules::Contest(id) => mult_place(id, &q),
                    _ => q.band.trim().to_ascii_lowercase(),
                };
                result.awaited(&place, kind);
            }
        }
        if credit.points == 0 && result.nothing_new() {
            return result.not_counted(NotCounted::Station);
        }
        result.finish_mults()
    }

    /// IARU HF: strefę ITU albo skrót HQ podaje dopiero wymiana, więc ze znaku nic nie jest pewne.
    fn assess_iaru(
        &self,
        mut result: Assessment<'_>,
        q: &mut QsoRecord,
        prefix: &str,
    ) -> ContestAssessment {
        if q.srx_string.is_some() {
            if let Some(credit) = self.scope.credit(q) {
                for mult in credit.mults {
                    result.certain(mult);
                }
                return result.finish_mults();
            }
            q.srx_string = None;
        }
        let base = crate::core::prefix::PrefixMatcher::strip_operational_suffixes(&q.callsign);
        let zone = self.scope.credit(q).filter(|_| !base.ends_with("HQ"));
        match zone.and_then(|credit| credit.mults.into_iter().next()) {
            Some(mult) => {
                let zones = self.scope.zones.itu(prefix);
                result.one_of(&mult, zones, Uncertainty::ExchangeOnly);
            }
            None if base.ends_with("HQ") => result.awaited("", MultType::IaruHq),
            None => result.awaited(&q.band.trim().to_ascii_lowercase(), MultType::ItuZone),
        }
        result.finish_mults()
    }

    /// Ostatnie QSO sesji z tą stacją, w którym odebrano wymianę.
    fn received_from(&self, call: &str) -> Option<&Logged> {
        let ids = self.stations.get(call)?;
        let logged = ids.iter().filter_map(|id| self.qsos.get(id));
        logged
            .filter(|logged| logged.received.is_some())
            .max_by(|a, b| a.order.cmp(&b.order))
    }
}

/// Klucz pasma w osobnej numeracji pasm.
fn serial_band(band: &str) -> String {
    crate::core::bandplan::band_key(band.trim()).to_string()
}

impl Logged {
    /// Strefa CQ z odebranej wymiany, tak jak czyta ją wynik zawodów.
    fn zone_received(&self) -> Option<u32> {
        let words = self.received.iter().flat_map(|r| r.split_whitespace());
        let mut zones = words.filter_map(|word| word.parse::<u32>().ok());
        zones.find(|zone| (1..=40).contains(zone))
    }
}

/// Ocena w trakcie składania.
struct Assessment<'a> {
    snapshot: &'a ContestSnapshot,
    new_mults: Vec<MultKey>,
    possible: Vec<PossibleMult>,
    depends_on: Vec<u64>,
}

impl<'a> Assessment<'a> {
    fn new(snapshot: &'a ContestSnapshot, call: &str) -> Self {
        Self {
            snapshot,
            new_mults: Vec::new(),
            possible: Vec::new(),
            depends_on: vec![station_hash(call)],
        }
    }

    fn nothing_new(&self) -> bool {
        self.new_mults.is_empty() && self.possible.is_empty()
    }

    fn certain(&mut self, mult: MultKey) {
        self.depends_on.push(hash_of(&mult));
        if !self.snapshot.mults.contains_key(&mult) {
            self.new_mults.push(mult);
        }
    }

    /// Mnożnik liczony osobno w CW i w fonii: pewny, gdy brakuje go w obu.
    fn in_any_mode(&mut self, mult: MultKey, band: &str) {
        let band = band.trim().to_ascii_lowercase();
        let mut missing = 0;
        for mode in ["cw", "ph"] {
            let option = MultKey {
                band: format!("{band} {mode}"),
                ..mult.clone()
            };
            self.depends_on.push(hash_of(&option));
            missing += usize::from(!self.snapshot.mults.contains_key(&option));
        }
        match missing {
            0 => {}
            1 => self.possible.push(PossibleMult {
                kind: mult.kind,
                guess: Some(mult.value),
                missing: Vec::new(),
                why: Uncertainty::UnknownMode,
            }),
            _ => self.new_mults.push(mult),
        }
    }

    /// Mnożnik `guess` albo ten sam mnożnik z jedną ze stref `zones` kraju.
    fn one_of(&mut self, guess: &MultKey, zones: impl Iterator<Item = u32>, why: Uncertainty) {
        let mut options: Vec<String> = zones.map(|zone| format!("{zone:02}")).collect();
        if !options.contains(&guess.value) {
            options.push(guess.value.clone());
        }
        options.retain(|value| {
            let option = MultKey {
                value: value.clone(),
                ..guess.clone()
            };
            self.depends_on.push(hash_of(&option));
            !self.snapshot.mults.contains_key(&option)
        });
        if !options.is_empty() {
            self.possible.push(PossibleMult {
                kind: guess.kind,
                guess: Some(guess.value.clone()),
                missing: options,
                why,
            });
        }
    }

    /// Mnożnik `kind`, którego wartość poda dopiero wymiana.
    fn awaited(&mut self, band: &str, kind: MultType) {
        // Mnożniki raz w zawodach (CQ 160) mają klucz bez pasma.
        let once = matches!(
            self.snapshot.scope.rules,
            Rules::Contest(ContestId::Cq160Cw | ContestId::Cq160Ssb)
        );
        let band = if once { "" } else { band };
        let worked = self.snapshot.worked.get(&(band.to_string(), kind));
        let worked = worked.copied().unwrap_or_default();
        if kind.total().is_some() {
            self.depends_on.push(complete_hash(band, kind));
        }
        if kind.total().is_none_or(|total| worked < total) {
            self.possible.push(PossibleMult {
                kind,
                guess: None,
                missing: Vec::new(),
                why: Uncertainty::ExchangeOnly,
            });
        }
    }

    fn finish_mults(self) -> ContestAssessment {
        let need = match self.new_mults.len() {
            0 if self.possible.is_empty() => ContestNeed::NewQso,
            0 => ContestNeed::PossibleMult,
            1 => ContestNeed::Mult,
            _ => ContestNeed::DoubleMult,
        };
        self.finish(need)
    }

    fn not_counted(self, reason: NotCounted) -> ContestAssessment {
        ContestAssessment {
            not_counted: Some(reason),
            ..self.finish(ContestNeed::NotCounted)
        }
    }

    fn finish(self, need: ContestNeed) -> ContestAssessment {
        ContestAssessment {
            need,
            new_mults: self.new_mults,
            possible: self.possible,
            not_counted: None,
            rules_known: !matches!(self.snapshot.scope.rules, Rules::DupesOnly { .. }),
            depends_on: self.depends_on.into(),
        }
    }
}

#[cfg(test)]
#[path = "contest_spot_tests.rs"]
mod tests;
