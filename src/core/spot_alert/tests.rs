// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy reguł i ochrony przed zalewem. Czas jest zawsze parametrem.

use super::engine::HISTORY_LIMIT;
use super::rule::{MAX_LIST_ITEMS, MAX_RULES};
use super::*;
use crate::core::i18n::Language;
use jiff::civil::date;

/// 2026-12-24 12:00:00 UTC.
const NOON: i64 = 1_798_113_600;

fn facts(call: &str) -> AlertFacts<'_> {
    AlertFacts {
        call,
        band: "20m",
        mode: Some(SpotCategory::Cw),
        need: SpotNeed::Atno,
        contest: None,
        dxcc: Some(339),
        continent: Some(Continent::As),
        sources: SpotSources::only(SpotSource::Telnet),
        human: true,
        reports: 1,
        reporters: vec![Reporter {
            call: "SP1ABC".to_string(),
            continent: Some(Continent::Eu),
            ..Reporter::default()
        }],
        comment: "",
        pota: false,
        sota: false,
        wwff: false,
        lotw: None,
        eqsl_ag: None,
        own_call: false,
        calls_me: false,
        today: date(2026, 12, 24),
    }
}

fn rule(id: u32, when: AlertConditions, action: AlertAction) -> AlertRule {
    AlertRule {
        id,
        name: format!("rule {id}"),
        starter: None,
        enabled: true,
        when,
        action,
    }
}

fn needed(id: u32, need: SpotNeed) -> AlertRule {
    let when = AlertConditions {
        needs: vec![need],
        ..AlertConditions::default()
    };
    rule(id, when, AlertAction::default())
}

fn settings(rules: Vec<AlertRule>) -> SpotAlertSettings {
    SpotAlertSettings {
        rules: rules.into_iter().map(StoredRule::from).collect(),
        ..SpotAlertSettings::default()
    }
}

fn moment(now: i64) -> Moment {
    Moment {
        now,
        local_minute: 12 * 60,
        transmitting: false,
    }
}

fn dx_spot(call: &str) -> crate::cluster::telnet::DxSpot {
    let line = format!("DX de SP9XYZ:    14010.0  {call}        CW                    1200Z");
    crate::cluster::telnet::parse_dx_spot(&line).unwrap()
}

fn record(spot: &AlertFacts<'_>, now: i64) -> AlertRecord {
    AlertRecord {
        number: 0,
        at: now,
        spot: dx_spot(spot.call),
        mode: Some("CW".to_string()),
        need: spot.need,
        contest: spot.contest,
        rules: Vec::new(),
        rule_names: Vec::new(),
        why: Vec::new(),
        reporter: Reporter::default(),
    }
}

/// Numery reguł, które zaalarmowały, i to, co zrobił alert.
fn alert(
    engine: &mut AlertEngine,
    settings: &SpotAlertSettings,
    spot: &AlertFacts<'_>,
    moment: Moment,
) -> Option<(Vec<u32>, Outcome)> {
    let due = engine.due(settings, spot, SpotSource::Telnet, moment.now);
    if due.is_empty() {
        return None;
    }
    let ids = due.iter().map(|rule| rule.id).collect();
    let outcome = engine.raise(settings, &due, record(spot, moment.now), moment);
    Some((ids, outcome))
}

#[test]
fn v160_1d_call_patterns_cover_the_whole_call() {
    for (pattern, call, expected) in [
        ("SP6INA", "SP6INA", true),
        ("sp6ina", "SP6INA", true),
        ("SP6INA", "SP6INA/P", false),
        ("SP6IN", "SP6INA", false),
        ("*/P", "SP6INA/P", true),
        ("*/P", "SP6INA/QRP", false),
        ("*/P", "SP6INA/PM", false),
        ("3Y0*", "3Y0J", true),
        ("3Y0*", "3Y0", true),
        ("3Y0*", "LA3Y0", false),
        ("*INA*", "SP6INA/P", true),
        ("SP?INA", "SP6INA", true),
        ("SP?INA", "SPINA", false),
        ("??1*", "SP1ABC", true),
        ("*1*1*", "SP1AB1C", true),
        ("*1*1*", "SP1ABC", false),
        ("*", "K1ABC", true),
        ("", "K1ABC", false),
        ("  ", "K1ABC", false),
        ("***", "", true),
        ("?", "", false),
    ] {
        assert_eq!(matches_call(pattern, call), expected, "{pattern} {call}");
    }
    // Wiele gwiazdek nie zawiesza dopasowania.
    let call = "A".repeat(32);
    assert!(!matches_call(
        &"*A".repeat(20).replace("AA", "A*B"),
        &format!("{call}C")
    ));
}

/// Zmienia warunki reguły i spot tak, żeby warunek był spełniony (`true`) albo nie.
type Case = fn(&mut AlertConditions, &mut AlertFacts<'_>, bool);

/// Każdy warunek z osobna: spełniony przepuszcza spot, niespełniony go zatrzymuje i jest jedynym
/// podanym powodem.
#[test]
fn v160_1d_every_condition_can_stop_a_rule() {
    let cases: [(Condition, Case); 19] = [
        (Condition::Need, |when, spot, ok| {
            when.needs = vec![SpotNeed::NewBand, SpotNeed::Atno];
            spot.need = if ok { SpotNeed::Atno } else { SpotNeed::Worked };
        }),
        (Condition::Contest, |when, spot, ok| {
            when.contest = vec![ContestNeed::Mult];
            spot.contest = ok.then_some(ContestNeed::Mult);
        }),
        (Condition::Calls, |when, _, ok| {
            when.calls = vec![
                "P5*".to_string(),
                if ok { "JA?XX" } else { "JA" }.to_string(),
            ];
        }),
        (Condition::ExcludedCalls, |when, _, ok| {
            when.excluded_calls = vec![if ok { "K*" } else { "JA*" }.to_string()];
        }),
        (Condition::Bands, |when, _, ok| {
            when.bands = vec![if ok { "20M" } else { "40m" }.to_string()];
        }),
        (Condition::Modes, |when, spot, ok| {
            when.modes = vec![SpotCategory::Cw];
            spot.mode = ok.then_some(SpotCategory::Cw);
        }),
        (Condition::Countries, |when, spot, ok| {
            when.countries = vec![339];
            spot.dxcc = ok.then_some(339);
        }),
        (Condition::Continents, |when, spot, ok| {
            when.continents = vec![Continent::As, Continent::Oc];
            spot.continent = ok.then_some(Continent::Oc);
        }),
        (Condition::Sources, |when, _, ok| {
            when.sources = vec![if ok {
                SpotSource::Telnet
            } else {
                SpotSource::Rbn
            }];
        }),
        (Condition::HumansOnly, |when, spot, ok| {
            when.humans_only = true;
            spot.human = ok;
        }),
        (Condition::MinReports, |when, spot, ok| {
            when.min_reports = Some(3);
            spot.reports = if ok { 3 } else { 2 };
        }),
        (Condition::SpotterContinents, |when, spot, ok| {
            when.spotter_continents = vec![Continent::Eu];
            spot.reporters[0].continent = ok.then_some(Continent::Eu);
        }),
        (Condition::SkimmerDistance, |when, spot, ok| {
            when.max_skimmer_km = Some(1500);
            spot.reporters[0].skimmer_km = ok.then_some(1500);
        }),
        (Condition::Comment, |when, spot, ok| {
            when.comment = " qrp ".to_string();
            spot.comment = if ok { "tnx QRPp" } else { "tnx" };
        }),
        (Condition::Awards, |when, spot, ok| {
            when.awards = vec![AwardProgram::Sota];
            (spot.pota, spot.sota) = (!ok, ok);
        }),
        (Condition::Lotw, |when, spot, ok| {
            when.lotw = Some(LotwCondition {
                max_days: 30,
                base_call: false,
            });
            let day = if ok {
                date(2026, 11, 24)
            } else {
                date(2026, 11, 23)
            };
            spot.lotw = Some(LotwUser::Exact(day));
        }),
        (Condition::EqslAg, |when, spot, ok| {
            when.eqsl_ag = Some(AgCondition { base_call: false });
            spot.eqsl_ag = Some(AgMember {
                base_call: !ok,
                last_upload: None,
            });
        }),
        (Condition::OwnCall, |when, spot, ok| {
            when.own_call = true;
            spot.own_call = ok;
        }),
        (Condition::CallsMe, |when, spot, ok| {
            when.calls_me = true;
            spot.calls_me = ok;
        }),
    ];
    assert_eq!(cases.map(|(condition, _)| condition), Condition::ALL);
    for (condition, case) in cases {
        for ok in [true, false] {
            let mut when = AlertConditions::default();
            let mut spot = facts("JA1XX");
            case(&mut when, &mut spot, ok);
            assert!(condition.is_set(&when), "{condition:?}");
            assert_eq!(when.matches(&spot), ok, "{condition:?} {ok}");
            let unmet = if ok { vec![] } else { vec![condition] };
            assert_eq!(when.unmet(&spot), unmet, "{condition:?}");
        }
    }
}

/// Brak danych nie spełnia warunku, a znak podstawowy LoTW wymaga osobnej zgody.
#[test]
fn v160_1d_missing_data_and_the_base_call_do_not_meet_a_condition() {
    let mut when = AlertConditions {
        lotw: Some(LotwCondition {
            max_days: 365,
            base_call: false,
        }),
        ..AlertConditions::default()
    };
    let mut spot = facts("SP6INA/P");
    assert!(!when.matches(&spot), "no list, or the call is not on it");
    spot.lotw = Some(LotwUser::BaseCall(date(2026, 12, 1)));
    assert!(!when.matches(&spot));
    when.lotw = Some(LotwCondition {
        max_days: 365,
        base_call: true,
    });
    assert!(when.matches(&spot));

    let mut far = facts("JA1XX");
    far.reporters.clear();
    for when in [
        AlertConditions {
            max_skimmer_km: Some(20_000),
            ..AlertConditions::default()
        },
        AlertConditions {
            spotter_continents: Continent::ALL.to_vec(),
            ..AlertConditions::default()
        },
    ] {
        assert!(!when.matches(&far), "{when:?}");
    }
}

/// Dekody WSJT-X alarmują tylko w regułach, które wybrały to źródło, a własny spot — nigdy.
#[test]
fn v160_1d_decodes_alert_only_where_they_are_selected() {
    use SpotSource::{Local, Telnet, Wsjtx};
    let any = needed(1, SpotNeed::Atno);
    let mut decodes = needed(2, SpotNeed::Atno);
    decodes.when.sources = vec![SpotSource::Wsjtx, SpotSource::Local];
    let mut two = needed(3, SpotNeed::Atno);
    two.when.min_reports = Some(2);
    let settings = settings(vec![any, decodes, two]);
    let due = |sources: &[SpotSource], reports: u32, latest: SpotSource| {
        let mut spot = facts("JA1XX");
        spot.sources = SpotSources::default();
        for source in sources {
            spot.sources.insert(*source);
        }
        spot.reports = reports;
        let due = AlertEngine::default().due(&settings, &spot, latest, NOON);
        due.iter().map(|rule| rule.id).collect::<Vec<_>>()
    };
    assert_eq!(due(&[Wsjtx], 1, Wsjtx), [2]);
    assert_eq!(due(&[Telnet], 1, Telnet), [1]);
    // Dekod dopełnił liczbę zgłoszeń, ale reguła 3 go nie wybrała.
    assert_eq!(due(&[Telnet, Wsjtx], 2, Wsjtx), [2]);
    assert_eq!(due(&[Telnet, Wsjtx], 2, Telnet), [1, 2, 3]);
    assert_eq!(due(&[Local], 1, Local), [0; 0]);
    assert_eq!(due(&[Telnet, Local], 2, Local), [0; 0]);
    assert_eq!(due(&[Local, Telnet], 2, Telnet), [1, 3]);
}

/// Ta sama stacja nie powtarza się w odstępie reguły; inne pasmo i inna klasa emisji alarmują.
#[test]
fn v160_1d_a_station_repeats_after_the_interval_or_on_another_band() {
    let settings = settings(vec![needed(1, SpotNeed::Atno)]);
    let mut engine = AlertEngine::default();
    let mut spot = facts("JA1XX");
    assert!(alert(&mut engine, &settings, &spot, moment(NOON)).is_some());
    let last = moment(NOON + 15 * 60 - 1);
    assert_eq!(alert(&mut engine, &settings, &spot, last), None);
    spot.band = "40m";
    assert!(alert(&mut engine, &settings, &spot, last).is_some());
    spot.mode = Some(SpotCategory::Digital);
    assert!(alert(&mut engine, &settings, &spot, last).is_some());
    assert_eq!(alert(&mut engine, &settings, &spot, last), None);
    (spot.band, spot.mode) = ("20m", Some(SpotCategory::Cw));
    assert!(alert(&mut engine, &settings, &spot, moment(NOON + 15 * 60)).is_some());
    engine.forget_repeats();
    assert!(alert(&mut engine, &settings, &spot, moment(NOON + 15 * 60)).is_some());
}

/// Kilka reguł naraz to jeden alert z ich listą i dźwiękiem pierwszej, która go ma.
#[test]
fn v160_1d_several_rules_make_one_alert() {
    let sound = |sound| AlertAction {
        sound,
        ..AlertAction::default()
    };
    let calls = AlertConditions {
        calls: vec!["JA*".to_string()],
        ..AlertConditions::default()
    };
    let mut silent = needed(7, SpotNeed::Atno);
    silent.action.toast = false;
    let other = needed(5, SpotNeed::Worked);
    let first = rule(3, calls.clone(), sound(Some(AlertSound::Low)));
    let second = rule(1, calls, sound(Some(AlertSound::TwoTones)));
    let settings = settings(vec![silent, other, first, second]);
    let mut engine = AlertEngine::default();
    let (ids, outcome) = alert(&mut engine, &settings, &facts("JA1XX"), moment(NOON)).unwrap();
    assert_eq!(ids, [7, 3, 1]);
    let expected = Outcome {
        sound: Some(AlertSound::Low),
        toast: true,
    };
    assert_eq!(outcome, expected);
    assert_eq!(engine.history().len(), 1);
}

/// Zalew 1000 pasujących spotów: w limicie dymki i dźwięki, reszta w jednym komunikacie, a
/// historia i pamięć mają stały rozmiar.
#[test]
fn v160_1d_a_flood_is_limited_and_summed_up_once() {
    let mut loud = needed(1, SpotNeed::Atno);
    loud.action.sound = Some(AlertSound::Short);
    let settings = settings(vec![loud]);
    let mut engine = AlertEngine::default();
    let calls: Vec<String> = (0..1000).map(|n| format!("JA{n}X")).collect();
    let (mut sounds, mut toasts) = (0, 0);
    for (n, call) in calls.iter().enumerate() {
        // 50 spotów na sekundę.
        let now = NOON + n as i64 / 50;
        let (_, outcome) = alert(&mut engine, &settings, &facts(call), moment(now)).unwrap();
        sounds += usize::from(outcome.sound.is_some());
        toasts += usize::from(outcome.toast);
        assert_eq!(engine.take_summary(now), None, "the series goes on");
    }
    assert_eq!((sounds, toasts), (4, 6));
    assert_eq!(engine.history().len(), HISTORY_LIMIT);
    assert_eq!(engine.history().back().unwrap().spot.dx_call, "JA999X");
    assert_eq!(engine.history().back().unwrap().number, 1000);
    assert_eq!(engine.unread(), HISTORY_LIMIT);
    let last = NOON + 19;
    assert_eq!(engine.next_event_in(last), Some(5));
    assert_eq!(engine.take_summary(last + 4), None);
    assert_eq!(engine.take_summary(last + 5), Some(994));
    assert_eq!(engine.take_summary(last + 100), None, "only once");
    assert_eq!(engine.next_event_in(last + 100), None);
    let later = alert(&mut engine, &settings, &facts("JA1ZZ"), moment(last + 61));
    assert!(later.unwrap().1.toast, "the limit is per minute");

    // Seria bez końca: komunikat najpóźniej po 30 s.
    engine.hold_back(last + 200);
    (201..=230).for_each(|s| engine.hold_back(last + s));
    assert_eq!(engine.take_summary(last + 229), None);
    assert_eq!(engine.take_summary(last + 230), Some(31));
}

/// Pamięć powtórek jest ograniczona także przy ciągłym strumieniu różnych stacji.
#[test]
fn v160_1d_the_memory_of_repeats_is_bounded() {
    let settings = settings(vec![needed(1, SpotNeed::Atno)]);
    let mut engine = AlertEngine::default();
    for n in 0..60_000 {
        let call = format!("JA{n}X");
        let due = engine.due(&settings, &facts(&call), SpotSource::Telnet, NOON + n / 100);
        assert_eq!(due.len(), 1);
        assert!(engine.repeats_len() <= 20_000, "{}", engine.repeats_len());
    }
    let recent = facts("JA59999X");
    let due = engine.due(&settings, &recent, SpotSource::Telnet, NOON + 600);
    assert_eq!(due.len(), 0);
}

/// Cisza i nadawanie wyłączają tylko dźwięk; pominięty dźwięk nie zużywa limitu.
#[test]
fn v160_1d_silence_and_transmitting_stop_only_the_sound() {
    let mut loud = needed(1, SpotNeed::Atno);
    loud.action = AlertAction {
        sound: Some(AlertSound::TwoTones),
        repeat_minutes: 0,
        ..AlertAction::default()
    };
    let mut settings = settings(vec![loud]);
    settings.max_toasts = 30;
    let mut engine = AlertEngine::default();
    let spot = facts("JA1XX");
    let sound = |engine: &mut AlertEngine, settings: &SpotAlertSettings, at: Moment| {
        let (_, outcome) = alert(engine, settings, &spot, at).unwrap();
        assert!(outcome.toast);
        outcome.sound.is_some()
    };
    let transmitting = Moment {
        transmitting: true,
        ..moment(NOON)
    };
    for _ in 0..10 {
        assert!(!sound(&mut engine, &settings, transmitting));
    }
    assert!(sound(&mut engine, &settings, moment(NOON)));

    engine.mute_until(Some(NOON + 15 * 60));
    let end = NOON + 15 * 60;
    assert_eq!(
        engine.silence(&settings, moment(NOON)),
        Some(Silence::Until(end))
    );
    assert_eq!(engine.next_event_in(NOON), Some(15 * 60));
    assert!(!sound(&mut engine, &settings, moment(end - 1)));
    assert!(sound(&mut engine, &settings, moment(end)), "ends by itself");
    settings.muted = true;
    assert!(!sound(&mut engine, &settings, moment(end + 9999)));
    assert_eq!(engine.silence(&settings, moment(end)), Some(Silence::Muted));
    settings.muted = false;
    settings.quiet_hours.enabled = true;
    let night = Moment {
        local_minute: 23 * 60,
        ..moment(end + 9999)
    };
    assert!(!sound(&mut engine, &settings, night));
    assert_eq!(engine.silence(&settings, night), Some(Silence::QuietHours));
    assert!(sound(&mut engine, &settings, moment(end + 9999)));
}

#[test]
fn v160_1d_quiet_hours_cross_midnight() {
    let hours = |from: u16, to: u16| QuietHours {
        enabled: true,
        from,
        to,
    };
    let night = hours(22 * 60, 7 * 60);
    for (minute, expected) in [
        (22 * 60 - 1, false),
        (22 * 60, true),
        (24 * 60 - 1, true),
        (0, true),
        (7 * 60 - 1, true),
        (7 * 60, false),
        (12 * 60, false),
    ] {
        assert_eq!(night.contains(minute), expected, "{minute}");
    }
    let day = hours(13 * 60, 14 * 60);
    assert!(day.contains(13 * 60) && !day.contains(14 * 60) && !day.contains(0));
    assert!(hours(60, 60).contains(0), "a whole day");
    assert!(!QuietHours::default().contains(0), "off by default");
}

/// Stare zgłoszenia nie alarmują: według czasu spotu, z historii węzła i sprzed połączenia.
#[test]
fn v160_1d_old_reports_do_not_alert() {
    let report = |time: &str| Report {
        source: SpotSource::Telnet,
        by: Reporter::default(),
        time_utc: time.to_string(),
        received_at: NOON,
        history: false,
        calls_me: false,
    };
    for (time, now, fresh) in [
        ("1200", NOON, true),
        ("1150", NOON, true),
        ("1149", NOON, false),
        ("0000", NOON, false),
        // Zegar zgłaszającego spieszy się najwyżej o kwadrans.
        ("1215", NOON, true),
        ("1216", NOON, false),
        ("1200Z", NOON, true),
        // Północ UTC.
        ("2355", NOON + 12 * 3600 + 3 * 60, true),
        ("2350", NOON + 12 * 3600 + 3 * 60, false),
        ("0003", NOON + 12 * 3600 + 3 * 60, true),
        // Bez czytelnego czasu liczy się chwila odbioru.
        ("", NOON, true),
        ("9999", NOON, true),
        ("12:00", NOON, true),
        ("żó", NOON, true),
    ] {
        let mut report = report(time);
        report.received_at = now;
        assert_eq!(report.is_fresh(now, None), fresh, "{time} at {now}");
    }
    let waited = report("");
    assert!(waited.is_fresh(NOON + 600, None));
    assert!(!waited.is_fresh(NOON + 601, None));

    let mut history = report("1200");
    history.history = true;
    assert!(!history.is_fresh(NOON, None), "sh/dx, even when recent");

    // Spot sprzed połączenia jest z partii, którą węzeł przysłał na początek.
    let connected = Some(NOON - 60);
    assert!(!report("1155").is_fresh(NOON, connected));
    assert!(
        report("1158").is_fresh(NOON, connected),
        "accuracy of a minute"
    );
    assert!(report("1200").is_fresh(NOON, connected));
    let mut pota = report("1155");
    pota.source = SpotSource::Pota;
    assert!(pota.is_fresh(NOON, connected), "not from the node");
}

/// Stara konfiguracja dostaje zestaw startowy, w którym działa tylko nowy kraj; usunięta reguła
/// wraca dopiero na żądanie.
#[test]
fn v160_1d_the_starter_set_and_its_restore() {
    let settings: SpotAlertSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(settings, SpotAlertSettings::default());
    assert_eq!(settings.rules.len(), StarterRule::ALL.len());
    let active: Vec<&AlertRule> = settings.active().collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].starter, Some(StarterRule::NewCountry));
    assert_eq!(active[0].when.needs, [SpotNeed::Atno]);
    assert_eq!(active[0].action.sound, Some(AlertSound::TwoTones));
    assert!(active[0].action.toast);

    let mut edited = settings;
    edited.rules.remove(0);
    edited.rules[0].known_mut().unwrap().name = "Mine".to_string();
    let text = serde_json::to_string(&edited).unwrap();
    let mut loaded: SpotAlertSettings = serde_json::from_str(&text).unwrap();
    assert_eq!(loaded, edited, "the deleted rule stays deleted");
    assert_eq!(loaded.restore_starters(), 1);
    assert_eq!(loaded.restore_starters(), 0);
    assert_eq!(loaded.rules.len(), StarterRule::ALL.len());
    assert_eq!(loaded.rules[0].title(Language::En), "Mine");
    assert_eq!(
        loaded.rules[StarterRule::ALL.len() - 1].title(Language::En),
        "New country (ATNO)"
    );
    assert_eq!(loaded.free_id(), 100);
}

/// Reguła z nieznanym warunkiem, polem albo wartością nie działa i wraca do pliku bez zmian.
#[test]
fn v160_1d_a_rule_from_a_newer_version_is_kept_but_never_widened() {
    let good = serde_json::to_value(needed(1, SpotNeed::Atno)).unwrap();
    let mut variants = Vec::new();
    for (path, value) in [
        ("/when/moon_phase", serde_json::json!("full")),
        ("/when/needs", serde_json::json!(["atno", "new_grid"])),
        ("/when/sources", serde_json::json!(["satellite"])),
        ("/when/lotw", serde_json::json!({"max_days": 3, "state": 1})),
        ("/when/min_reports", serde_json::json!("two")),
        ("/action/vibrate", serde_json::json!(true)),
        ("/action/sound", serde_json::json!("trumpet")),
        ("/valid_until", serde_json::json!(5)),
    ] {
        let mut rule = good.clone();
        let (parent, name) = path.rsplit_once('/').unwrap();
        rule.pointer_mut(parent).unwrap()[name] = value;
        variants.push(rule);
    }
    let count = variants.len();
    // Własny numer: powtórzony byłby naprawiony.
    variants.push(serde_json::to_value(needed(2, SpotNeed::Atno)).unwrap());
    let stored = serde_json::json!({ "rules": variants, "max_toasts": 9 });
    let settings: SpotAlertSettings = serde_json::from_value(stored.clone()).unwrap();
    for index in 0..count {
        assert_eq!(
            settings.problem(index),
            Some(RuleProblem::Unreadable),
            "{index}"
        );
        assert_eq!(settings.rules[index].title(Language::En), "rule 1");
    }
    assert_eq!(settings.problem(count), None);
    assert_eq!(settings.active().count(), 1);
    let saved = serde_json::to_value(&settings).unwrap();
    assert_eq!(saved["rules"], stored["rules"]);
    assert_eq!(settings.max_toasts, 9);
}

/// Reguła bez warunków, z za długim polem i ponad limit nie działa, a okno zna powód.
#[test]
fn v160_1d_rules_have_limits() {
    let empty = rule(1, AlertConditions::default(), AlertAction::default());
    assert_eq!(empty.problem(), Some(RuleProblem::NoConditions));
    let mut only_excluded = empty.clone();
    only_excluded.when.excluded_calls = vec!["K*".to_string()];
    assert_eq!(only_excluded.problem(), Some(RuleProblem::NoConditions));
    let mut long = needed(1, SpotNeed::Atno);
    long.when.comment = "x".repeat(41);
    assert_eq!(long.problem(), Some(RuleProblem::TooLong));
    let mut many = needed(1, SpotNeed::Atno);
    many.when.calls = vec!["K*".to_string(); MAX_LIST_ITEMS + 1];
    assert_eq!(many.problem(), Some(RuleProblem::TooLong));

    let rules = (0..60).map(|id| needed(id, SpotNeed::Atno)).collect();
    let settings = settings(rules);
    assert_eq!(settings.active().count(), MAX_RULES);
    assert_eq!(settings.problem(MAX_RULES), Some(RuleProblem::OverLimit));
    assert_eq!(settings.problem(MAX_RULES - 1), None);
}

/// Numery reguł, także nieczytelnych, w kolejności listy.
fn numbers(settings: &SpotAlertSettings) -> Vec<u64> {
    let rules = serde_json::to_value(&settings.rules).unwrap();
    let rules = rules.as_array().unwrap().iter();
    rules.map(|rule| rule["id"].as_u64().unwrap()).collect()
}

/// `C-MED-01`: wczytanie naprawia powtórzone numery. Żadna reguła nie ginie, pierwsza zachowuje
/// swój numer, a nieczytelne wracają do pliku bez zmian.
#[test]
fn v160_1d1_c_med_01_loading_repairs_repeated_numbers() {
    let known = |id: u32, name: &str| {
        let mut rule = serde_json::to_value(needed(id, SpotNeed::Atno)).unwrap();
        rule["name"] = name.into();
        rule
    };
    let unreadable = |id: u32| serde_json::json!({"id": id, "name": "Aurora", "aurora": 5});
    let mut rules = vec![
        known(1, "A"),
        known(1, "B"),
        known(7, "C"),
        unreadable(7),
        unreadable(7),
        known(100, "D"),
        known(100, "E"),
        unreadable(101),
    ];
    // Także reguły ponad limit.
    rules.extend((0..MAX_RULES).map(|_| known(100, "F")));
    let stored = serde_json::json!({ "rules": rules });
    let settings: SpotAlertSettings = serde_json::from_value(stored).unwrap();
    assert_eq!(settings.rules.len(), rules.len());
    let ids = numbers(&settings);
    assert_eq!((ids[0], ids[5]), (1, 100), "the first one keeps its number");
    let mut used: std::collections::HashSet<u64> = [7, 101].into();
    for (index, rule) in settings.rules.iter().enumerate() {
        assert_eq!(rule.title(Language::En), rules[index]["name"]);
        match rule.known() {
            Some(rule) => assert!(used.insert(u64::from(rule.id)), "{index}: {ids:?}"),
            None => assert_eq!(serde_json::to_value(rule).unwrap(), rules[index]),
        }
    }
    let text = serde_json::to_string(&settings).unwrap();
    let again: SpotAlertSettings = serde_json::from_str(&text).unwrap();
    assert_eq!(again, settings, "nothing to repair the second time");
}

/// `C-MED-01`: reguła zestawu startowego nie dostaje numeru innej reguły.
#[test]
fn v160_1d1_c_med_01_the_starter_set_keeps_the_numbers_unique() {
    let mut settings = settings(vec![
        needed(1, SpotNeed::Atno),
        needed(3, SpotNeed::NewBand),
    ]);
    assert_eq!(settings.restore_starters(), StarterRule::ALL.len());
    let ids = numbers(&settings);
    let unique: std::collections::HashSet<&u64> = ids.iter().collect();
    assert_eq!(unique.len(), 2 + StarterRule::ALL.len(), "{ids:?}");
    assert_eq!(ids[..2], [1, 3], "the rules of the operator do not change");
}
