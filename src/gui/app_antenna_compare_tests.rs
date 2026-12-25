// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Porównanie anten w programie (`v1.6.0` #3, `3B`): zbieranie zgłoszeń, zmiana stanu, wynik,
//! podpowiedź RBN i `MY_ANTENNA`.

use super::hearing::{psk, reports};
use super::map::texts;
use super::spot_alerts::now;
use super::spot_status::status_app;
use super::*;
use crate::core::antenna_compare::Verdict;
use crate::core::feed::FeedClock;
use crate::core::feed::testing::ManualClock;
use crate::core::hearing::{Heard, HeardSource};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::shortcuts::ShortcutPrefs;
use crate::core::station::{
    AntennaCompareSettings, AppConfig, EquipmentCategory, EquipmentItem, TxState,
};
use crate::gui::a11y::audit::capture as capture_tree;
use crate::gui::app::app_shortcuts::load_shortcuts;
use crate::gui::command_palette::COMMANDS;
use crate::gui::shortcuts::AppAction;

type Clock = std::sync::Arc<ManualClock>;

fn view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::antenna_compare_view::render_body(app, ui);
}

fn state(antenna: &str, note: &str) -> TxState {
    TxState {
        antenna: antenna.to_string(),
        note: note.to_string(),
    }
}

/// Program z dwoma stanami, który zbiera zgłoszenia SP6INA.
fn comparing(dir: &std::path::Path) -> (Box<SpLogApp>, Clock) {
    let clock = ManualClock::at(now());
    let mut app = status_app(dir);
    app.feeds.clock = clock.clone();
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    app.config.antenna_compare.states = vec![state("Dipole", ""), state("GP", "10 W")];
    app.poll_hearing();
    app.set_antenna_comparison(true);
    (app, clock)
}

fn heard(receiver: &str, clock: &Clock, snr: i16) -> Heard {
    let mut heard = psk(receiver, "SP6INA", "IO91");
    heard.at = clock.now().unix;
    heard.snr_db = Some(snr);
    heard
}

/// Dziesięć minut na stanie, a w środku zgłoszenia ośmiu odbiorców.
fn on_the_air(app: &mut SpLogApp, clock: &Clock, name: &str, snr: i16) {
    app.choose_tx_state(Some(name.to_string()));
    clock.advance(300);
    let reported = (0..8).map(|i| heard(&format!("G{i}TST"), clock, snr));
    let event = reports("SP6INA", reported.collect());
    app.accept_reports(event, clock.now().unix);
    clock.advance(300);
}

/// Oba stany trafiają do porównania, choć lista „Kto mnie słyszy” pamięta tylko najświeższe
/// zgłoszenie odbiorcy; wyłączone porównanie nic nie zbiera.
#[test]
fn v160_3b_reports_of_both_states_reach_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = comparing(dir.path());
    app.set_antenna_comparison(false);
    on_the_air(&mut app, &clock, "Dipole", 0);
    assert!(app.hearing.compare.history.is_empty(), "collecting is off");
    assert_eq!(app.hearing.compare.timeline.current(), None);

    app.set_antenna_comparison(true);
    for (name, snr) in [("Dipole", 3), ("GP 10 W", 9), ("Dipole", 3), ("GP 10 W", 9)] {
        on_the_air(&mut app, &clock, name, snr);
    }
    app.refresh_hearing_rows();
    assert_eq!(app.hearing.rows.len(), 8, "the list keeps the newest");
    assert_eq!(app.hearing.compare.history.len(), 32);
    app.refresh_antenna_comparison();
    let band = &app.hearing.compare.result.value().bands[0];
    assert_eq!((band.pairs, band.receivers, band.median_db), (16, 8, 6.0));
    assert_eq!(band.verdict, Verdict::BetterB, "A was chosen first");
    assert_eq!(band.sectors.iter().flatten().count(), 1);

    let builds = app.hearing.compare.result.builds;
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    assert_eq!(app.hearing.compare.result.builds, builds, "nothing changed");
    app.config.station.callsign = "SP9NEW".to_string();
    app.poll_hearing();
    assert!(app.hearing.compare.history.is_empty(), "another callsign");
}

/// Okno w każdym języku: werdykt, liczby, zdanie o propagacji, nazwy kontrolek i kopia wyniku.
#[test]
fn v160_3b_the_comparison_window_explains_itself_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = comparing(dir.path());
    for (name, snr) in [("Dipole", 3), ("GP 10 W", 9)] {
        on_the_air(&mut app, &clock, name, snr);
    }
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        s17g_warm_up(&ctx, &mut app, &mut view);
        let shown = texts(&s17g_frame(&ctx, &mut app, Vec::new(), &mut view)).join("\n");
        let better = Msg::new(key::COMPARE_BETTER)
            .arg("name", "GP 10 W")
            .text(lang);
        let verdict = format!("20m · PSK Reporter: {better}");
        let caution = tr(key::COMPARE_CAUTION, lang);
        let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        for text in [verdict.as_str(), "+6.0 dB", caution] {
            assert!(plain(&shown).contains(&plain(text)), "{lang:?} {text}");
        }
        let ctx = egui::Context::default();
        let mut tree = None;
        for _ in 0..2 {
            tree = Some(capture_tree(&ctx, Vec::new(), |ui| view(&mut app, ui)));
        }
        assert_eq!(tree.unwrap().unnamed_controls().len(), 0, "{lang:?}");

        app.refresh_antenna_comparison();
        let result = app.hearing.compare.result.value();
        let pair = ("Dipole", "GP 10 W");
        let copy = crate::gui::antenna_compare_view::comparison_text(result, pair, lang);
        for text in ["A = Dipole, B = GP 10 W", &verdict, caution] {
            assert!(copy.contains(text), "{lang:?} {text}: {copy}");
        }
    }
}

/// Jeden klik, paleta i skrót zmieniają stan. Skrót nie ma klawisza, dopóki operator go nie
/// wybierze, a bez dwóch stanów otwiera okno i mówi, czego brakuje.
#[test]
fn v160_3b_the_state_is_changed_by_a_click_the_palette_and_a_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = comparing(dir.path());
    app.gui.appearance.language = Language::En;
    let current = |app: &SpLogApp| {
        let current = app.hearing.compare.timeline.current();
        current.map(str::to_string).unwrap_or_default()
    };
    app.toggle_tx_state();
    assert!(app.hearing.compare.window, "no two states yet");
    assert_eq!(current(&app), "");

    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    s17g_click_text(&ctx, &mut app, "Dipole", 0, &mut view);
    assert_eq!(current(&app), "Dipole");
    s17g_click_text(&ctx, &mut app, "GP 10 W", 0, &mut view);
    assert_eq!(current(&app), "GP 10 W");
    let command = COMMANDS.iter();
    let command = command
        .clone()
        .find(|c| c.action == Some(AppAction::ToggleTxState));
    (command.expect("in the palette").run)(&mut app);
    assert_eq!(current(&app), "Dipole");

    let shortcuts = &app.gui.shortcuts.registry;
    let action = AppAction::ToggleTxState;
    assert_eq!(
        shortcuts.label_for_action(action),
        None,
        "no key by default"
    );
    let mut prefs = ShortcutPrefs::default();
    let keys = vec!["Ctrl+Shift+F9".to_string()];
    prefs.changes.insert(action.id().to_string(), keys);
    let chosen = load_shortcuts(&prefs);
    assert_eq!(chosen.rejected, []);
    assert_eq!(
        chosen.registry.label_for_action(action),
        Some("Ctrl+Shift+F9")
    );
}

/// `MY_ANTENNA` trafia do nowego QSO tylko po włączeniu, tylko z wybranego stanu i bez mocy.
#[test]
fn v160_3b_my_antenna_is_written_only_on_request_and_without_the_power() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = comparing(dir.path());
    app.entry.callsign = "DL1ABC".to_string();
    app.choose_tx_state(Some("GP 10 W".to_string()));
    let written = |app: &SpLogApp| app.draft_qso_from_entry().my_antenna;
    assert_eq!(written(&app), None, "off by default");
    app.config.antenna_compare.write_my_antenna = true;
    assert_eq!(written(&app).as_deref(), Some("GP"), "without the power");
    app.config.antenna_compare.states.push(state("", "5 W"));
    app.choose_tx_state(Some("5 W".to_string()));
    assert_eq!(written(&app), None, "a state without an antenna");
    app.choose_tx_state(None);
    assert_eq!(written(&app), None, "nothing is chosen");
    app.choose_tx_state(Some("Dipole".to_string()));
    assert_eq!(written(&app).as_deref(), Some("Dipole"));
    app.set_antenna_comparison(false);
    assert_eq!(written(&app), None, "the comparison is off");
}

/// Zapis z formularza i z okna zawodów wpisuje wybraną antenę do dziennika.
#[test]
fn v160_3b_my_antenna_reaches_the_log_from_the_form_and_the_contest_window() {
    for (name, save) in super::psk_send::SAVES {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _clock) = comparing(dir.path());
        app.choose_tx_state(Some("GP 10 W".to_string()));
        for (call, write) in [("SP9OFF", false), ("SP9YES", true)] {
            app.config.antenna_compare.write_my_antenna = write;
            ready_to_save(&mut app, call);
            save(&mut app);
        }
        let mut saved: Vec<(String, Option<String>)> = (rows(&mut app).into_iter())
            .map(|qso| (qso.callsign, qso.my_antenna))
            .filter(|(call, _)| call.starts_with("SP9"))
            .collect();
        saved.sort();
        let expected = [("SP9OFF", None), ("SP9YES", Some("GP"))];
        let expected = expected.map(|(call, name)| (call.to_string(), name.map(str::to_string)));
        assert_eq!(saved, expected, "{name}");
    }
}

/// Licznik RBN pokazuje, kiedy ta sama częstotliwość znów ma sens; program jej nie zmienia.
#[test]
fn v160_3b_the_rbn_hint_counts_ten_minutes_on_this_frequency() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, clock) = comparing(dir.path());
    app.gui.appearance.language = Language::En;
    app.cat.rig_state.frequency_hz = 14_025_100;
    app.cat.vfo.frequency_known = true;
    let mut skimmer = heard("DL8TST", &clock, 12);
    (skimmer.source, skimmer.locator) = (HeardSource::Rbn, None);
    app.note_for_comparison(&[skimmer], clock.now().unix);
    clock.advance(60);
    assert_eq!(app.rbn_repeat_wait(), Some(540));
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    let shown = texts(&s17g_frame(&ctx, &mut app, Vec::new(), &mut view)).join(" ");
    assert!(shown.contains("9:00"), "{shown}");
    assert_eq!(app.cat.rig_state.frequency_hz, 14_025_100, "untouched");
    app.cat.rig_state.frequency_hz = 14_025_400;
    assert_eq!(app.rbn_repeat_wait(), None, "300 Hz away");
    app.cat.rig_state.frequency_hz = 14_025_100;
    clock.advance(540);
    assert_eq!(app.rbn_repeat_wait(), None, "ten minutes later");
}

/// Anteny z księgi stacji są do wyboru; stare i nowsze ustawienia wczytują się bez strat.
#[test]
fn v160_3b_antennas_come_from_the_ledger_and_old_settings_load() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value["cat_port"] = 4777.into();
    value.as_object_mut().unwrap().remove("antenna_compare");
    let read: AppConfig = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(read.antenna_compare, AntennaCompareSettings::default());
    assert!(!read.antenna_compare.write_my_antenna);
    value["antenna_compare"] = serde_json::json!({
        "states": [{"antenna": "GP", "note": "10 W", "later": 1}], "later": true
    });
    let read: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(read.antenna_compare.states, [state("GP", "10 W")]);
    assert_eq!(
        (read.antenna_compare.pair_minutes, read.cat_port),
        (15, 4777)
    );

    let dir = tempfile::tempdir().unwrap();
    let (mut app, _clock) = comparing(dir.path());
    app.gui.appearance.language = Language::En;
    app.config.equipment = vec![EquipmentItem {
        id: "1".to_string(),
        category: EquipmentCategory::Antenna,
        model: "R-8".to_string(),
        manufacturer: "Cushcraft".to_string(),
        serial_number: None,
        purchase_date: None,
        notes: None,
    }];
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut view);
    let ledger = tr(key::COMPARE_FROM_LEDGER, Language::En);
    s17g_click_text(&ctx, &mut app, ledger, 0, &mut view);
    s17g_click_text(&ctx, &mut app, "Cushcraft R-8", 0, &mut view);
    assert_eq!(app.hearing.compare.new_antenna, "Cushcraft R-8");
    s17g_click_text(&ctx, &mut app, "Add", 0, &mut view);
    assert_eq!(app.config.antenna_compare.states.len(), 3);
    assert_eq!(
        app.config.antenna_compare.states[2],
        state("Cushcraft R-8", "")
    );
}
