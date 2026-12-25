// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Kalendarz i zapowiedzi” (`v1.6.0` #3, `3A`). Znaki stacji są zmyślone.

use super::spot_alerts::toasts;
use super::spot_status::status_app;
use super::*;
use crate::cluster::wwff::Agenda;
use crate::core::calendar::Range;
use crate::core::calendar::store::Outcome;
use crate::core::feed::testing::ManualClock;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::spot_alert_window::render_spot_alerts_body;
use crate::gui::state::calendar::CalendarTab;
use crate::media::sounds::played;
use std::path::Path;

/// 2026-12-25 05:48 UTC.
const NOW: i64 = 1_798_177_680;

const EVENTS: &str = "BEGIN:VCALENDAR
PRODID:-//T//EN
X-WR-CALNAME:Test calendar
BEGIN:VEVENT
SUMMARY:Japan (JA9ZZZ)
DTSTART;VALUE=DATE:20261224
DTEND;VALUE=DATE:20261229
DESCRIPTION:QSL via buro
END:VEVENT
BEGIN:VEVENT
SUMMARY:CQ World Wide DX Contest\\, SSB
DTSTART:20261226T000000Z
DTEND:20261227T235959Z
END:VEVENT
BEGIN:VEVENT
SUMMARY:Local net
DTSTART:20261225T190000
END:VEVENT
END:VCALENDAR
";

fn draw(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::calendar_view::render_body(app, ui);
}

fn alerts(app: &mut SpLogApp, ui: &mut egui::Ui) {
    render_spot_alerts_body(app, ui);
}

fn wait(app: &mut SpLogApp, what: &str, ready: impl Fn(&SpLogApp) -> bool) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !ready(app) {
        assert!(std::time::Instant::now() < limit, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.poll_calendar();
    }
}

fn calendar_app(dir: &Path) -> (Box<SpLogApp>, Arc<ManualClock>) {
    let mut app = status_app(dir);
    let clock = ManualClock::at(NOW);
    app.feeds.clock = clock.clone();
    app.config.station.gridsquare = "JO81".to_string();
    app.start_calendar(&dir.join("calendars"));
    load(&mut app, dir, "dx.ics", EVENTS);
    app.calendar.range = Range::All;
    (app, clock)
}

fn load(app: &mut SpLogApp, dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    app.calendar.outcome = None;
    app.add_calendar_file(path);
    wait(app, "file", |app| app.calendar.outcome.is_some());
}

fn select(app: &mut SpLogApp, title: &str) {
    let entries = app.calendar.entries.iter();
    app.calendar.selected = entries.clone().find(|entry| entry.title == title).cloned();
    assert!(app.calendar.selected.is_some(), "{title}");
}

fn shown(app: &mut SpLogApp, text: &str) -> usize {
    let ctx = egui::Context::default();
    let mut view = draw as fn(&mut SpLogApp, &mut egui::Ui);
    s17g_warm_up(&ctx, app, &mut view);
    let shapes = s17g_frame(&ctx, app, Vec::new(), &mut view);
    s17g_text_rects(&shapes, text).len()
}

fn click(app: &mut SpLogApp, text: &str, mut view: fn(&mut SpLogApp, &mut egui::Ui)) {
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, app, &mut view);
    s17g_click_text(&ctx, app, text, 0, &mut view);
}

/// Bez wskazanego pliku program nic nie robi, a w testach i przed startem nie czyta dysku.
#[test]
fn v160_3a_the_calendar_starts_empty() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.poll_calendar();
    assert!(app.calendar.worker.is_none());
    let lang = app.gui.appearance.language;
    assert_eq!(shown(&mut app, tr(key::CALENDAR_NO_FILES, lang)), 1);
}

/// W każdym języku kontrolki mają nazwy, a zdarzenie pokazuje termin, kraj i niepewność.
#[test]
fn v160_3a_the_window_shows_events_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    select(&mut app, "Japan (JA9ZZZ)");
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        for tab in [CalendarTab::Events, CalendarTab::Agendas] {
            app.calendar.tab = tab;
            let ctx = egui::Context::default();
            let view: V150View = |app, ui| draw(app, ui);
            let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
            assert_eq!(tree.unnamed_controls().len(), 0, "{lang:?} {tab:?}");
        }
        app.calendar.tab = CalendarTab::Events;
        // Koniec w pliku jest wyłączny: ostatni dzień to 28 grudnia.
        assert_eq!(shown(&mut app, "2026-12-24 – 2026-12-28"), 1, "{lang:?}");
        assert_eq!(shown(&mut app, tr(key::CALENDAR_ON_NOW, lang)), 1);
        let unclear = format!("⚠ {}", tr(key::CALENDAR_UNCERTAIN, lang));
        assert_eq!(shown(&mut app, &unclear), 1, "{lang:?}");
        assert_eq!(shown(&mut app, tr(key::CALENDAR_MAKE_ALERT, lang)), 1);
    }
    let facts = app.calendar_facts("JA9ZZZ");
    assert_eq!(facts.country, "Japan");
    assert!(
        facts
            .distance_km
            .is_some_and(|km| (8000.0..9500.0).contains(&km))
    );
    assert!(
        facts
            .azimuth_deg
            .is_some_and(|deg| (20.0..70.0).contains(&deg))
    );
}

/// „Potrzebne” na każdym paśmie jest tą samą oceną, którą mają spoty, i zmienia się z dziennikiem.
#[test]
fn v160_3a_needed_bands_are_the_ones_of_the_spots() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    assert!(app.settle_needed(std::time::Duration::from_secs(20)));
    let facts = app.calendar_facts("JA9ZZZ");
    assert_eq!(
        facts.needs.len(),
        super::super::app_hearing::CALENDAR_BANDS.len()
    );
    for (band, need) in &facts.needs {
        let spot = app.assess_spot("JA9ZZZ", band, None);
        assert_eq!(*need, spot.rating.assessment.need, "{band}");
    }
    // Drugie pytanie jest z pamięci, a zmiana ocen ją czyści.
    let again = app.calendar_facts("JA9ZZZ");
    assert!(Arc::ptr_eq(&facts, &again));
    app.cluster.clear_badges();
    let fresh = app.calendar_facts("JA9ZZZ");
    assert!(!Arc::ptr_eq(&facts, &fresh));
}

/// Klik otwiera gotową regułę do sprawdzenia; bez zatwierdzenia nic się nie zapisuje.
#[test]
fn v160_3a_an_alert_rule_waits_for_the_operator() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    let lang = app.gui.appearance.language;
    let before = app.config.spot_alerts.clone();
    let button = tr(key::CALENDAR_MAKE_ALERT, lang);

    select(&mut app, "Japan (JA9ZZZ)");
    click(&mut app, button, draw);
    assert!(app.cluster.alerts.window.open);
    let proposed = app.cluster.alerts.window.proposed.clone().unwrap();
    assert_eq!(proposed.when.calls, ["JA9ZZZ"]);
    assert_eq!(proposed.problem(), None);
    assert_eq!(app.config.spot_alerts, before, "shown, not saved");
    click(&mut app, tr(key::ALERTS_PROPOSED_DROP, lang), alerts);
    assert!(app.cluster.alerts.window.proposed.is_none());
    assert_eq!(app.config.spot_alerts, before);

    click(&mut app, button, draw);
    click(&mut app, tr(key::ALERTS_PROPOSED_SAVE, lang), alerts);
    let rules = &app.config.spot_alerts.rules;
    assert_eq!(rules.len(), before.rules.len() + 1);
    let saved = rules.last().and_then(|rule| rule.known()).unwrap();
    assert_eq!(saved.when.calls, ["JA9ZZZ"]);
    assert_eq!(saved.name, "Japan (JA9ZZZ)");
    let ids: std::collections::HashSet<u32> = rules
        .iter()
        .filter_map(|rule| Some(rule.known()?.id))
        .collect();
    assert_eq!(ids.len(), rules.len(), "every rule has its own number");
}

/// Tytuł bez pewnego znaku nie daje reguły, a zawody nie uruchamiają sesji.
#[test]
fn v160_3a_a_contest_entry_suggests_rules_and_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    let lang = app.gui.appearance.language;
    select(&mut app, "CQ World Wide DX Contest, SSB");
    let contest = app.calendar.selected.as_ref().unwrap().contest.unwrap();
    let text = Msg::new(key::CALENDAR_CONTEST_RULES).arg("name", contest);
    assert_eq!(shown(&mut app, &text.text(lang)), 1);
    assert_eq!(shown(&mut app, tr(key::CALENDAR_MAKE_ALERT, lang)), 0);
    let name = app.contest.name.clone();
    click(&mut app, tr(key::CALENDAR_OPEN_CONTEST, lang), draw);
    assert!(app.active_contest_session().is_none());
    assert_eq!(app.contest.name, name, "the choice belongs to the operator");
}

/// Wybrane zdarzenie przypomina raz przed początkiem, a cisza dotyczy tylko dźwięku.
#[test]
fn v160_3a_a_chosen_event_reminds_once_and_keeps_quiet_hours() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = calendar_app(dir.path());
    app.config.spot_alerts.muted = true;
    select(&mut app, "CQ World Wide DX Contest, SSB");
    let key = app.calendar.selected.as_ref().unwrap().key.clone();
    app.toggle_reminder(&key);
    app.poll_calendar();
    assert_eq!(toasts(&app).len(), 0);
    let lead = i64::from(app.calendar.reminders.lead_minutes) * 60;
    let start = key.start;
    assert_eq!(app.calendar.next_reminder, Some(start - lead));
    let _ = played::take();
    clock.advance(u64::try_from(start - lead - NOW).unwrap() - 1);
    app.poll_calendar();
    assert_eq!(toasts(&app).len(), 0);
    clock.advance(1);
    app.poll_calendar();
    assert_eq!(toasts(&app).len(), 1);
    assert!(toasts(&app)[0].contains("CQ World Wide DX Contest, SSB"));
    assert_eq!(played::take().len(), 0, "the alerts are muted");
    clock.advance(120);
    app.poll_calendar();
    assert_eq!(toasts(&app).len(), 1);
}

/// Bliskie zdarzenia dają jedno przypomnienie, z dźwiękiem, gdy cisza jest wyłączona.
#[test]
fn v160_3a_events_missed_during_sleep_are_one_reminder() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = calendar_app(dir.path());
    let more = "BEGIN:VCALENDAR
PRODID:-//T//EN
X-WR-CALNAME:Second
BEGIN:VEVENT
SUMMARY:Kiribati (T39ZZ)
DTSTART;VALUE=DATE:20261226
DTEND;VALUE=DATE:20261230
END:VEVENT
END:VCALENDAR
";
    load(&mut app, dir.path(), "more.ics", more);
    app.config.spot_alerts.muted = false;
    app.config.spot_alerts.quiet_hours.enabled = false;
    for title in ["CQ World Wide DX Contest, SSB", "Kiribati (T39ZZ)"] {
        select(&mut app, title);
        let key = app.calendar.selected.as_ref().unwrap().key.clone();
        app.toggle_reminder(&key);
    }
    app.poll_calendar();
    let _ = played::take();
    clock.advance(36 * 3600);
    app.poll_calendar();
    wait(&mut app, "new day", |app| app.calendar.worker.is_some());
    assert_eq!(toasts(&app).len(), 1, "{:?}", toasts(&app));
    assert!(toasts(&app)[0].contains("Kiribati (T39ZZ)"));
    assert_eq!(played::take().len(), 1);
}

/// Klatka bierze gotowe dane: nie czyta pliku i nie przegląda całej listy.
#[test]
fn v160_3a_a_frame_does_not_read_or_sort_the_calendar() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    let title = "Japan (JA9ZZZ)";
    assert_eq!(shown(&mut app, title), 1);
    // Wybór pozycji z pamięci zostaje, dopóki nie zmieni się zakres, minuta albo lista.
    app.calendar.picked.clear();
    assert_eq!(shown(&mut app, title), 0);
    app.calendar.range = Range::Week;
    assert_eq!(shown(&mut app, title), 1);
    std::fs::remove_dir_all(dir.path().join("calendars")).unwrap();
    assert_eq!(shown(&mut app, title), 1);
}

/// Zły plik daje zrozumiały powód i nie usuwa tego, co jest.
#[test]
fn v160_3a_a_bad_file_keeps_the_calendar_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    let count = app.calendar.entries.len();
    load(&mut app, dir.path(), "page.ics", "<html>404</html>");
    assert_eq!(app.calendar.entries.len(), count);
    let Some(Outcome::Failed { file, error }) = app.calendar.outcome.clone() else {
        panic!("{:?}", app.calendar.outcome);
    };
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let text = Msg::new(key::CALENDAR_NOT_READ)
            .arg("file", &file)
            .arg("error", error.msg().text(lang));
        assert_eq!(shown(&mut app, &text.text(lang)), 1, "{lang:?}");
    }
}

/// Zapowiedź WWFF to plan: jest osobno od spotów, trwająca ma znacznik, a klik daje regułę.
#[test]
fn v160_3a_wwff_agendas_are_plans_with_an_alert() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = calendar_app(dir.path());
    let lang = app.gui.appearance.language;
    app.calendar.tab = CalendarTab::Agendas;
    assert_eq!(shown(&mut app, tr(key::CALENDAR_AGENDA_OFF, lang)), 1);
    app.config.cluster_spots.wwff_spots = true;
    assert_eq!(shown(&mut app, tr(key::CALENDAR_NO_AGENDAS, lang)), 1);
    let agenda = |call: &str, start: i64| Agenda {
        call: call.to_string(),
        reference: "SPFF-9999".to_string(),
        start,
        end: start + 7200,
        bands: vec!["20m".to_string()],
        modes: vec!["CW".to_string()],
        remarks: String::new(),
    };
    let list = vec![agenda("SP0ZZZ", NOW - 60), agenda("SP0YYY", NOW + 86_400)];
    app.cluster.awards.agendas = Arc::new(list);
    let spots = app.cluster.spots.len();
    assert_eq!(shown(&mut app, "SPFF-9999"), 2);
    assert_eq!(shown(&mut app, tr(key::CALENDAR_ON_NOW, lang)), 1);
    app.calendar.range = Range::Now;
    assert_eq!(shown(&mut app, "SPFF-9999"), 1);
    assert_eq!(app.cluster.spots.len(), spots, "a plan is not a spot");
    let alert = Msg::new(key::CALENDAR_ALERT_FOR).arg("call", "SP0ZZZ");
    click(&mut app, &alert.text(lang), draw);
    let proposed = app.cluster.alerts.window.proposed.clone().unwrap();
    assert_eq!(proposed.when.calls, ["SP0ZZZ"]);
}
