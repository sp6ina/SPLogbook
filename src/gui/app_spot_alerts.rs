// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Alerty spotów (`v1.6.0` #1, `1D`): podłączenie reguł ([`crate::core::spot_alert`]) do listy
//! spotów, dymków, dźwięków i wtyczek. Alert korzysta z tej samej oceny co odznaka spotu
//! ([`SpLogApp::spot_rating`]), więc nie mogą się różnić.

use super::SpLogApp;
use crate::cat::tx_arbiter::TxArbiterState;
use crate::cluster::aggregator::{SpotKey, SpotSource, normalize_call};
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::rbn::skimmer_base_call;
use crate::cluster::spot_awards::SpotRefs;
use crate::cluster::spot_info::{SpotMode, category_of};
use crate::cluster::telnet::DxSpot;
use crate::core::i18n::{Language, Msg, key};
use crate::core::prefix::PrefixMatcher;
use crate::core::spot_alert::{
    AlertFacts, AlertRecord, AlertSound, Condition, Continent, Moment, Report, Reporter,
};
use crate::core::spot_need::SpotNeed;
use crate::core::{eqsl_ag, lotw_users};
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::spot_alerts::AwaitingSpot;
use crate::gui::state::spot_mark::{SpotMark, SpotRating};
use crate::media::sounds::{self, Chime};
use crate::plugins::SpotAlertHookContext;
use std::time::Duration;

/// Bez wiadomości z WSJT-X przez ten czas jego ostatni stan „nadaje” jest nieaktualny (program
/// melduje się co 15 s).
const WSJTX_SILENT: Duration = Duration::from_secs(60);

impl From<AlertSound> for Chime {
    fn from(sound: AlertSound) -> Self {
        match sound {
            AlertSound::TwoTones => Self::NewDxcc,
            AlertSound::ThreeTones => Self::NewIota,
            AlertSound::Rising => Self::BandOpened,
            AlertSound::Low => Self::Duplicate,
            AlertSound::Short => Self::QsoSaved,
        }
    }
}

/// Znak bez sufiksów pracy (`/P`, `/QRP`…) i prefiksu kraju: najdłuższa część między `/`.
pub(super) fn home_call(call: &str) -> &str {
    PrefixMatcher::strip_operational_suffixes(call)
        .split('/')
        .max_by_key(|part| part.len())
        .unwrap_or(call)
}

/// Status alertu słownie i symbolem: jak odznaka spotu na liście.
pub(crate) fn alert_mark(need: SpotNeed, rating: SpotRating) -> SpotMark {
    match rating.contest {
        Some(contest) => SpotMark::Contest {
            need: contest,
            atno: need == SpotNeed::Atno,
        },
        None => SpotMark::Award(SpotBadgeKind::from(need)),
    }
}

/// O czym mówi dymek alertu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertKind {
    /// Stacja, której szukała reguła.
    Station,
    /// Ktoś słyszy operatora.
    Heard,
    /// Stacja woła operatora.
    CallsMe,
}

/// Treść dymka: status, znak, pasmo, częstotliwość i reguły; dla własnego znaku także kto słyszy.
pub(crate) fn alert_text(record: &AlertRecord, kind: AlertKind, lang: Language) -> String {
    let mark = record_mark(record);
    let status = format!("{} {}", mark.suffix().trim(), mark.name(lang));
    let message = if kind == AlertKind::Heard {
        let by = &record.reporter;
        let place = by
            .continent
            .map(|continent| format!(" ({})", continent.code()));
        let snr = by.snr_db.map(|snr| format!(", {snr} dB"));
        Msg::new(key::ALERTS_TOAST_HEARD).arg(
            "by",
            format!(
                "{}{}{}",
                by.call,
                place.unwrap_or_default(),
                snr.unwrap_or_default()
            ),
        )
    } else {
        let text = match kind {
            AlertKind::CallsMe => key::ALERTS_TOAST_CALLS_ME,
            AlertKind::Station | AlertKind::Heard => key::ALERTS_TOAST,
        };
        Msg::new(text).arg("status", status.trim())
    };
    message
        .arg("call", &record.spot.dx_call)
        .arg("band", &record.spot.band)
        .arg("freq", format!("{:.1}", record.spot.frequency_khz))
        .arg("rules", record.rule_names.join(", "))
        .text(lang)
}

/// Odznaka spotu z chwili alertu.
pub(crate) fn record_mark(record: &AlertRecord) -> SpotMark {
    let rating = SpotRating {
        contest: record.contest,
        ..SpotRating::UNKNOWN
    };
    alert_mark(record.need, rating)
}

impl SpLogApp {
    /// Czy znak należy do operatora (także z dodatkiem albo prefiksem kraju).
    pub(crate) fn is_own_call(&self, call: &str) -> bool {
        let own = normalize_call(&self.config.station.callsign);
        let own = home_call(&own);
        own.len() >= 3 && call.split('/').any(|part| part.eq_ignore_ascii_case(own))
    }

    fn continent_of(&self, call: &str) -> Option<Continent> {
        let country = self.services.prefix_matcher.lookup(call)?;
        Continent::from_code(&country.continent)
    }

    /// Kto zgłosił spot: dane jednego zgłoszenia, przed scaleniem z wpisem listy.
    pub(crate) fn spot_report(&self, spot: &DxSpot) -> Report {
        let mut source = spot.origin.source;
        let call = skimmer_base_call(&spot.spotter).to_ascii_uppercase();
        // Własny spot, który wrócił z klastra, nie jest wiadomością.
        if source != SpotSource::Wsjtx && self.is_own_call(&call) {
            source = SpotSource::Local;
        }
        let rbn = spot.rbn.as_deref();
        Report {
            source,
            by: Reporter {
                continent: (source != SpotSource::Wsjtx)
                    .then(|| self.continent_of(&call))
                    .flatten(),
                skimmer_km: rbn
                    .and_then(|_| self.distance_to_callsign_km(&call))
                    .map(|km| km.round() as u32),
                snr_db: rbn.and_then(|rbn| rbn.snr_db),
                call,
            },
            time_utc: spot.time_utc.clone(),
            received_at: spot.received_at,
            history: spot.origin.history,
            calls_me: false,
        }
    }

    /// Dane spotu z listy dla reguł. `latest` to zgłoszenie, które właśnie przyszło; `uses` mówi,
    /// których warunków potrzebują reguły — reszta droższych danych nie jest liczona.
    pub(crate) fn alert_facts<'a>(
        &self,
        spot: &'a DxSpot,
        rating: SpotRating,
        latest: Option<&Report>,
        now: i64,
        uses: impl Fn(Condition) -> bool,
    ) -> AlertFacts<'a> {
        let country = self.services.prefix_matcher.lookup(&spot.dx_call);
        let mut reporters: Vec<Reporter> =
            latest.map(|latest| latest.by.clone()).into_iter().collect();
        let known_by = |condition: Condition| uses(condition) || uses(Condition::OwnCall);
        if known_by(Condition::SpotterContinents) || known_by(Condition::SkimmerDistance) {
            // Podpis wpisu z samych dekodów to nazwa programu, a nie znak.
            let signed = spot.origin.human.is_some() || spot.origin.source != SpotSource::Wsjtx;
            let signed = signed.then(|| skimmer_base_call(&spot.spotter).to_ascii_uppercase());
            reporters.extend(signed.map(|call| Reporter {
                continent: self.continent_of(&call),
                call,
                ..Reporter::default()
            }));
            reporters.extend(spot.rbn.as_deref().map(|rbn| {
                let call = skimmer_base_call(&rbn.skimmer).to_ascii_uppercase();
                Reporter {
                    continent: self.continent_of(&call),
                    skimmer_km: rbn.distance_km,
                    snr_db: rbn.snr_db,
                    call,
                }
            }));
        }
        let refs = if uses(Condition::Awards) {
            SpotRefs::of(spot)
        } else {
            SpotRefs::default()
        };
        let has = |program| refs.first(program).is_some();
        AlertFacts {
            call: &spot.dx_call,
            band: &spot.band,
            mode: category_of(spot, self.config.active_bandplan()),
            need: rating.assessment.need,
            contest: rating.contest,
            dxcc: country.as_ref().map(|country| country.dxcc),
            continent: country.and_then(|country| Continent::from_code(&country.continent)),
            sources: spot.origin.sources,
            // Jak filtr „HUMAN” listy: stację zgłosił człowiek, a nie same automaty.
            human: !spot.is_skimmer,
            reports: spot.origin.reports,
            own_call: uses(Condition::OwnCall)
                && self.is_own_call(&spot.dx_call)
                && reporters.iter().any(|by| !self.is_own_call(&by.call)),
            reporters,
            comment: &spot.comment,
            pota: has(AwardProgram::Pota),
            sota: has(AwardProgram::Sota),
            wwff: has(AwardProgram::Wwff),
            lotw: uses(Condition::Lotw)
                .then(|| self.cluster.alerts.lotw.find(&spot.dx_call))
                .flatten(),
            eqsl_ag: uses(Condition::EqslAg)
                .then(|| self.cluster.alerts.eqsl_ag.find(&spot.dx_call))
                .flatten(),
            calls_me: latest.is_some_and(|latest| latest.calls_me),
            today: jiff::Timestamp::from_second(now)
                .unwrap_or_default()
                .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .date(),
        }
    }

    /// Czy dziennik jest wczytany, a w trwających zawodach także QSO właśnie tej sesji. Sesja,
    /// której nie udało się wczytać, nie wstrzymuje alertów: spoty mają wtedy status dyplomowy.
    fn can_rate_alerts(&self) -> bool {
        let session = &self.cluster.contest.session;
        let session_missing = self.shows_contest_statuses()
            && self.contest_spots().is_none()
            && (session.is_loading() || !session.has_failed());
        let journal = &self.active_journal.id;
        self.cluster.needed.snapshot(journal).is_some() && !session_missing
    }

    /// Zgłoszenie przyjęte na początek listy: nowa stacja albo kolejne zgłoszenie, które mogło
    /// dopiero spełnić regułę. Bez wczytanego dziennika nic nie jest „nowe”: spot czeka na niego.
    pub(crate) fn alert_on_report(&mut self, report: Report, now: i64) {
        if !self.config.notifications.spot_alerts
            || report.source == SpotSource::Local
            || !report.is_fresh(now, self.cluster.alerts.connected_at)
        {
            return;
        }
        let Some(spot) = self.cluster.spots.first() else {
            return;
        };
        if !self.can_rate_alerts() {
            let awaiting = &mut self.cluster.alerts.awaiting;
            if awaiting.len() >= AwaitingSpot::LIMIT {
                awaiting.pop_front();
            }
            awaiting.push_back(AwaitingSpot {
                key: SpotKey::of(spot),
                first_seen: spot.origin.first_seen,
                report,
            });
            return;
        }
        let spot = spot.clone();
        let rating = self.spot_rating(&spot);
        self.alert_on_spot(&spot, rating, &report, now);
    }

    /// Stacja z dekodu, która nie trafia na listę spotów, z oceną z listy stacji. Dekody przychodzą
    /// co kilkanaście sekund, więc te sprzed wczytania dziennika nie czekają na niego.
    pub(super) fn alert_on_heard_station(
        &mut self,
        spot: &DxSpot,
        rating: SpotRating,
        calls_me: bool,
        now: i64,
    ) {
        if self.config.notifications.spot_alerts && self.can_rate_alerts() {
            let mut report = self.spot_report(spot);
            report.calls_me = calls_me;
            self.alert_on_spot(spot, rating, &report, now);
        }
    }

    fn alert_on_spot(&mut self, spot: &DxSpot, rating: SpotRating, report: &Report, now: i64) {
        if self.config.spot_alerts.active().next().is_none() {
            return;
        }
        let settings = &self.config.spot_alerts;
        let uses =
            |condition: Condition| settings.active().any(|rule| condition.is_set(&rule.when));
        let facts = self.alert_facts(spot, rating, Some(report), now, uses);
        let engine = &mut self.cluster.alerts.engine;
        let rules = engine.due(settings, &facts, report.source, now);
        if rules.is_empty() {
            return;
        }
        let lang = self.gui.appearance.language;
        let mode = self.spot_mode(spot);
        let record = AlertRecord {
            number: 0,
            at: now,
            spot: spot.clone(),
            mode: mode
                .as_ref()
                .map(|mode| SpotMode::log_mode(mode).to_string()),
            need: rating.assessment.need,
            contest: rating.contest,
            rules: rules.iter().map(|rule| rule.id).collect(),
            rule_names: rules.iter().map(|rule| rule.title(lang)).collect(),
            why: rules
                .iter()
                .map(|rule| rule.when.set_conditions())
                .collect(),
            reporter: report.by.clone(),
        };
        let kind = if rules.iter().any(|rule| rule.when.own_call) {
            AlertKind::Heard
        } else if report.calls_me {
            AlertKind::CallsMe
        } else {
            AlertKind::Station
        };
        let moment = self.alert_moment(now);
        let text = alert_text(&record, kind, lang);
        let hook = || SpotAlertHookContext {
            dx_call: record.spot.dx_call.clone(),
            freq_khz: record.spot.frequency_khz,
            band: record.spot.band.clone(),
            mode: record.mode.clone().unwrap_or_default(),
            status: record_mark(&record).hook_id().to_string(),
            rules: record.rule_names.clone(),
        };
        self.services.plugin_engine.run_on_spot_alert(hook);
        let engine = &mut self.cluster.alerts.engine;
        let outcome = engine.raise(settings, &rules, record, moment);
        if let Some(sound) = outcome.sound {
            sounds::play(sound.into());
        }
        if outcome.toast && !self.gui.chrome.toasts.push_alert(text) {
            engine.hold_back(now);
        }
    }

    /// Praca alertów w klatce: listy LoTW i eQSL AG, zmiana dziennika, spoty, które na niego czekały, i
    /// zbiorczy komunikat o alertach bez dymka.
    pub(crate) fn poll_spot_alerts(&mut self, now: i64) {
        let list = self.database_dir().join(lotw_users::FILE_NAME);
        let wake = self.repaint_waker();
        self.cluster.alerts.lotw.poll(&list, wake);
        let list = self.database_dir().join(eqsl_ag::FILE_NAME);
        let wake = self.repaint_waker();
        self.cluster.alerts.eqsl_ag.poll(&list, wake);
        let journal = &self.active_journal.id;
        if self.cluster.alerts.journal != *journal {
            self.cluster.alerts.journal.clone_from(journal);
            self.cluster.alerts.engine.forget_repeats();
        }
        if !self.config.notifications.spot_alerts {
            // Spot sprzed wyłączenia nie alarmuje także po ponownym włączeniu.
            self.cluster.alerts.awaiting.clear();
        }
        if !self.cluster.alerts.awaiting.is_empty() && self.can_rate_alerts() {
            self.alert_on_awaiting_spots(now);
        }
        if self.gui.chrome.toasts.accepts_alert()
            && let Some(count) = self.cluster.alerts.engine.take_summary(now)
        {
            let text = Msg::new(key::ALERTS_TOAST_MORE)
                .arg("count", count)
                .text(self.gui.appearance.language);
            self.gui.chrome.toasts.push_alert(text);
        }
    }

    /// Ocenia zgłoszenia, które czekały na dziennik: te, które są nadal na liście i świeże.
    fn alert_on_awaiting_spots(&mut self, now: i64) {
        let awaiting = &mut self.cluster.alerts.awaiting;
        let count = awaiting.len().min(AwaitingSpot::PER_FRAME);
        let batch: Vec<AwaitingSpot> = awaiting.drain(..count).collect();
        if !awaiting.is_empty() {
            self.runtime.request_repaint();
        }
        for waiting in batch {
            if !waiting
                .report
                .is_fresh(now, self.cluster.alerts.connected_at)
            {
                continue;
            }
            let mut listed = self.cluster.spots.iter();
            if let Some(spot) = listed.find(|spot| waiting.is_of(spot)).cloned() {
                let rating = self.spot_rating(&spot);
                self.alert_on_spot(&spot, rating, &waiting.report, now);
            }
        }
    }

    /// Chwila alertu: czas lokalny do godzin ciszy i nadawanie.
    pub(crate) fn alert_moment(&self, now: i64) -> Moment {
        let local = jiff::Timestamp::from_second(now)
            .unwrap_or_default()
            .to_zoned_datetime(jiff::tz::TimeZone::system());
        Moment {
            now,
            local_minute: local.hour() as u16 * 60 + local.minute() as u16,
            transmitting: self.is_transmitting(),
        }
    }

    /// Czy stacja nadaje, według tego, co program już wie: radia, klucza głosowego, CW i WSJT-X.
    /// Tylko odczyt; nieznany stan to brak nadawania.
    pub(crate) fn is_transmitting(&self) -> bool {
        let radio = self.cat.connected && (self.cat.ptt_active || self.cat.rig_state.ptt);
        let requested = matches!(
            self.cat.runtime.snapshot().tx_state,
            TxArbiterState::Requesting { .. }
                | TxArbiterState::Owned { .. }
                | TxArbiterState::Releasing { .. }
        );
        let cw = &self.gui.dialogs.cw_terminal_dialog;
        let wsjtx = &self.digital.wsjtx;
        let wsjtx_heard = wsjtx
            .last_message
            .is_some_and(|at| at.elapsed() < WSJTX_SILENT);
        radio
            || requested
            || self.voice_keyer.tx.is_gated_active()
            || cw.cw_lease_rig.is_some()
            || !cw.buffer.queued_text.is_empty()
            || (wsjtx_heard && wsjtx.clients.values().any(|client| client.transmitting))
    }
}
