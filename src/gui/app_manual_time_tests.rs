// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czas ręczny w formularzu QSO: zaległe łączności z papieru (`v1.6.0` #2, `2C`). Zaległe QSO
//! nie jest bieżące: radio go nie zmienia, a program go nie ogłasza.

use super::award_fields::{FORM, saved, value};
use super::callers::{Station, hear, station};
use super::entry_commands::{Desk, Place};
use super::*;
use crate::core::contest_session::ContestSession;
use crate::core::events::AppEvent;
use crate::core::feed::FeedClock;
use crate::core::feed::testing::ManualClock;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::manual_time::QsoMoment;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::manual_time_view::{DATE_ID, END_ID, FREQ_ID, STATUS_ID, TIME_ID};
use egui::{Key, Modifiers};
use std::sync::Arc;

/// 2026-12-26 12:00 UTC.
fn now() -> i64 {
    QsoMoment::from_adif("20261226", "1200").unwrap().unix()
}

async fn desk() -> (Desk, Arc<ManualClock>) {
    let mut desk = Desk::new(Place::Form).await;
    let clock = ManualClock::at(now());
    desk.app.feeds.clock = clock.clone();
    (desk, clock)
}

/// Stanowisko w trybie ręcznym z podaną chwilą.
async fn paper(date: &str, time: &str) -> (Desk, Arc<ManualClock>) {
    let (mut desk, clock) = desk().await;
    desk.app.enter_manual_time();
    set(&mut desk.app, date, time);
    desk.frame(Vec::new());
    (desk, clock)
}

fn set(app: &mut SpLogApp, date: &str, time: &str) {
    let manual = app.entry.manual.as_mut().unwrap();
    manual.set(QsoMoment::from_adif(date, time).unwrap());
}

/// Wejście do pola z zewnątrz; po zapisie fokus najpierw wraca do znaku.
fn focus(desk: &mut Desk, id: &str) {
    desk.frame(Vec::new());
    desk.focus_callsign();
    desk.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    desk.frame(Vec::new());
}

/// Wpis w pole jak z klawiatury: po wejściu zastępuje dawną wartość.
fn write(desk: &mut Desk, id: &str, text: &str) -> A11yTree {
    focus(desk, id);
    desk.type_text(text);
    desk.frame(Vec::new())
}

fn log_call(app: &mut SpLogApp, call: &str) {
    app.entry.callsign = call.to_string();
    app.on_callsign_changed();
    app.save_qso();
}

fn status(tree: &A11yTree) -> String {
    let node = tree.node(egui::Id::new(STATUS_ID)).unwrap();
    node.value().unwrap_or_default().to_string()
}

/// Nazwy przycisków i pól wyboru.
fn names(tree: &A11yTree) -> Vec<String> {
    let mut names = tree.names_with_role(egui::accesskit::Role::Button);
    names.extend(tree.names_with_role(egui::accesskit::Role::CheckBox));
    names
}

fn errors(app: &mut SpLogApp) -> Vec<String> {
    let toasts = std::mem::take(&mut app.gui.chrome.toasts);
    toasts.iter().map(|toast| toast.message.clone()).collect()
}

fn count(app: &SpLogApp) -> usize {
    let db = app.services.log_db.lock().unwrap();
    let all = db.get_all_qsos_for_journal(&app.active_journal.id);
    all.unwrap().len()
}

/// Odczyt radia przychodzi do formularza dwa razy: wprost i przez magistralę zdarzeń. Radio
/// w danych nie zna `FT8`, więc żadna z dróg nie może skasować emisji wybranej przez operatora.
#[test]
fn v160_2c_the_event_bus_keeps_the_digital_mode_of_the_form() {
    let mut app = qso_form_test_app();
    app.entry.mode = "FT8".to_string();
    app.cat.rig_state.mode = "PKTUSB".to_string();
    app.services.event_bus.publish(AppEvent::RigState {
        frequency_hz: 14_074_000,
        mode: "PKTUSB".to_string(),
        connected: true,
    });
    app.poll_event_bus();
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.entry.mode, "FT8");
}

/// Przepisywanie z klawiatury: skróty daty i czasu, `Enter`, następny znak. Seria trzyma datę,
/// czas, pasmo, emisję i częstotliwość, a fokus wraca do znaku.
#[tokio::test]
async fn v160_2c_old_contacts_are_copied_from_the_keyboard() {
    let (mut desk, _) = desk().await;
    assert!(desk.app.entry.manual.is_none(), "a start is always live");
    let theme = desk.app.gui.appearance.theme_preset;
    desk.key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT);
    desk.frame(Vec::new());
    assert!(desk.app.entry.manual.is_some());
    assert_eq!(desk.app.gui.appearance.theme_preset, theme, "not `Ctrl+T`");
    assert!(desk.ctx.memory(|m| m.has_focus(egui::Id::new(DATE_ID))));

    write(&mut desk, DATE_ID, "24");
    write(&mut desk, TIME_ID, "1413");
    write(&mut desk, FREQ_ID, "7,025");
    assert_eq!(desk.app.entry.band, "40m", "the band follows the frequency");
    desk.focus_callsign();
    desk.enter("SP9OLD");
    let first = saved(&desk.app, "SP9OLD");
    assert_eq!((&*first.qso_date, &*first.time_on), ("20261224", "1413"));
    assert_eq!(first.freq, Some(7.025));
    assert_eq!((&*first.band, &*first.mode), ("40m", "CW"));
    assert_eq!(first.time_off, None, "nothing is guessed");
    assert_eq!(desk.app.entry.callsign, "");
    assert!(desk.has_callsign_focus());

    // Ta sama godzina, inna minuta; `Enter` w czasie bez znaku prowadzi do znaku.
    let tree = write(&mut desk, TIME_ID, "7");
    assert_eq!(value(&tree, TIME_ID).as_deref(), Some("7"));
    desk.key(Key::Enter, Modifiers::NONE);
    desk.frame(Vec::new());
    assert!(desk.has_callsign_focus());
    desk.enter("SP8OLD");
    let second = saved(&desk.app, "SP8OLD");
    assert_eq!((&*second.qso_date, &*second.time_on), ("20261224", "1407"));
    assert_eq!((second.freq, &*second.band), (Some(7.025), "40m"));

    // Skrót wraca na żywo, a następne wejście zaczyna od ostatniego zaległego QSO.
    desk.key(Key::T, Modifiers::COMMAND | Modifiers::SHIFT);
    assert!(desk.app.entry.manual.is_none());
    assert_eq!(desk.app.entry.band, "20m", "the radio is still on 20 m");
    desk.app.enter_manual_time();
    let manual = desk.app.entry.manual.as_ref().unwrap();
    assert_eq!((&*manual.date, &*manual.time), ("2026-12-24", "14:07"));
    assert!(desk.sent().await.is_empty(), "the radio was not touched");
}

/// Bez zaległego QSO w tej sesji pierwsza chwila to ostatnie QSO z formularza, a potem teraz.
#[tokio::test]
async fn v160_2c_the_first_moment_is_the_last_typed_contact_or_now() {
    let (mut desk, _) = desk().await;
    desk.app.enter_manual_time();
    let manual = desk.app.entry.manual.as_ref().unwrap();
    assert_eq!((&*manual.date, &*manual.time), ("2026-12-26", "12:00"));
    desk.app.leave_manual_time();
    log_call(&mut desk.app, "SP7NOW");
    let live = saved(&desk.app, "SP7NOW");
    desk.app.enter_manual_time();
    let base = desk.app.entry.manual.as_ref().unwrap().base;
    assert_eq!(base.adif_date(), live.qso_date);
    assert_eq!(base.adif_time(), live.time_on);
}

/// Zła data, zła godzina, zła częstotliwość i przyszłość: powód pod polem, nic nie jest
/// zapisane, a wpis zostaje.
#[tokio::test]
async fn v160_2c_a_wrong_moment_blocks_the_save_and_keeps_the_entry() {
    let (mut desk, _) = paper("20261224", "1413").await;
    for (id, text, reason) in [
        (DATE_ID, "2026-02-30", key::MANUAL_TIME_BAD_DATE),
        (DATE_ID, "31", key::MANUAL_TIME_FUTURE),
        (TIME_ID, "2560", key::MANUAL_TIME_BAD_TIME),
        (END_ID, "99", key::MANUAL_TIME_BAD_TIME),
        (FREQ_ID, "abc", key::MANUAL_TIME_BAD_FREQUENCY),
    ] {
        set(&mut desk.app, "20261224", "1413");
        let manual = desk.app.entry.manual.as_mut().unwrap();
        manual.end.clear();
        manual.freq.clear();
        desk.app.entry.callsign = "SP9BAD".to_string();
        errors(&mut desk.app);
        let tree = write(&mut desk, id, text);
        let reason = tr(reason, Language::Pl);
        let shown = tree.label_texts();
        assert!(
            shown.iter().any(|line| line.contains(reason)),
            "{text}: {shown:?}"
        );
        desk.key(Key::Enter, Modifiers::NONE);
        assert_eq!(count(&desk.app), 0, "{text}");
        assert_eq!(desk.app.entry.callsign, "SP9BAD", "{text}");
        assert!(errors(&mut desk.app)[0].contains(reason), "{text}");
    }
    // Pięć minut na zegar.
    let manual = desk.app.entry.manual.as_mut().unwrap();
    manual.freq.clear();
    set(&mut desk.app, "20261226", "1205");
    desk.app.save_qso();
    assert_eq!(count(&desk.app), 1);
}

/// Koniec QSO: pusty zostaje pusty, wpisany trafia do `TIME_OFF`, a po północy także data.
#[tokio::test]
async fn v160_2c_the_end_of_a_contact_is_saved_only_when_typed() {
    let (mut desk, _) = paper("20261224", "2358").await;
    write(&mut desk, END_ID, "0004");
    log_call(&mut desk.app, "SP9END");
    let qso = saved(&desk.app, "SP9END");
    assert_eq!((&*qso.qso_date, &*qso.time_on), ("20261224", "2358"));
    assert_eq!(qso.time_off.as_deref(), Some("0004"));
    let adif = crate::core::adif::export_adif(std::slice::from_ref(&qso));
    for field in ["<TIME_OFF:4>0004", "<QSO_DATE_OFF:8>20261225"] {
        assert!(adif.contains(field), "{field}: {adif}");
    }
    // Koniec dotyczył tylko tamtego QSO, także po `Esc`.
    assert_eq!(desk.app.entry.manual.as_ref().unwrap().end, "");
    write(&mut desk, END_ID, "2359");
    desk.app.clear_qso_form();
    log_call(&mut desk.app, "SP9NIL");
    let qso = saved(&desk.app, "SP9NIL");
    assert_eq!(qso.time_off, None);
    write(&mut desk, END_ID, "2359");
    log_call(&mut desk.app, "SP9DAY");
    let qso = saved(&desk.app, "SP9DAY");
    assert_eq!(qso.time_off.as_deref(), Some("2359"));
    assert!(qso.extra_fields.is_empty(), "the same day needs no date");
}

/// Czas wcześniejszy niż w poprzednim wpisie: pytanie, a datę zmienia dopiero operator, jednym
/// klawiszem `+`.
#[tokio::test]
async fn v160_2c_an_earlier_time_asks_about_the_next_day() {
    let (mut desk, _) = paper("20261223", "2350").await;
    log_call(&mut desk.app, "SP9ONE");
    let ask = tr(key::MANUAL_TIME_NEXT_DAY, Language::Pl);
    let tree = desk.frame(Vec::new());
    assert!(!names(&tree).iter().any(|name| name.contains("23:50")));
    let tree = write(&mut desk, TIME_ID, "0010");
    let question = Msg::new(key::MANUAL_TIME_NEXT_DAY_HINT)
        .arg("time", "23:50")
        .text(Language::Pl);
    assert!(status(&tree).contains(&question), "{}", status(&tree));
    assert!(names(&tree).contains(&question), "the button {ask}");
    let moment = |desk: &Desk| {
        let manual = desk.app.entry.manual.as_ref().unwrap();
        manual.moment(now()).unwrap()
    };
    assert_eq!(moment(&desk).adif_date(), "20261223", "nothing by itself");
    desk.type_text("+");
    assert_eq!(moment(&desk).adif_date(), "20261224");
    assert_eq!(moment(&desk).adif_time(), "0010");
    let tree = desk.frame(Vec::new());
    assert!(!status(&tree).contains(&question));
}

/// Strzałki przesuwają chwilę o minutę, 10 minut, godzinę i dobę, także przez północ, i nie
/// uruchamiają skrótów programu.
#[tokio::test]
async fn v160_2c_arrows_move_the_moment() {
    let (mut desk, _) = paper("20261224", "2359").await;
    focus(&mut desk, TIME_ID);
    for (key, modifiers, expected) in [
        (Key::ArrowUp, Modifiers::NONE, "2026-12-25 00:00"),
        (Key::ArrowDown, Modifiers::NONE, "2026-12-24 23:59"),
        (Key::ArrowDown, Modifiers::SHIFT, "2026-12-24 23:49"),
        (Key::ArrowDown, Modifiers::CTRL, "2026-12-24 22:49"),
        (Key::ArrowUp, Modifiers::ALT, "2026-12-25 22:49"),
    ] {
        desk.key(key, modifiers);
        let manual = desk.app.entry.manual.as_ref().unwrap();
        assert_eq!(
            format!("{} {}", manual.date, manual.time),
            expected,
            "{key:?} {modifiers:?}"
        );
        assert!(desk.ctx.memory(|m| m.has_focus(egui::Id::new(TIME_ID))));
    }
}

/// Żadna droga radia nie zmienia zaległego wpisu, a puste pole MHz to QSO bez częstotliwości.
/// Po powrocie formularz znów idzie za radiem.
#[tokio::test]
async fn v160_2c_the_radio_does_not_change_an_old_contact() {
    let (mut desk, _) = paper("20261224", "1413").await;
    let app = &mut desk.app;
    app.entry.band = "80m".to_string();
    app.entry.mode = "SSB".to_string();
    let mut radio = app.cat.rig_state.clone();
    radio.connected = true;
    radio.frequency_hz = 21_020_000;
    radio.mode = "RTTY".to_string();
    app.update_cat_state_from_telemetry(radio, false);
    app.poll_event_bus();
    assert_eq!((&*app.entry.band, &*app.entry.mode), ("80m", "SSB"));
    app.mirror_vfo_frequency(28_020_000);
    app.mirror_vfo_mode("CW");
    app.services.event_bus.publish(AppEvent::RigState {
        frequency_hz: 28_030_000,
        mode: "CW".to_string(),
        connected: true,
    });
    app.poll_event_bus();
    app.press_vfo_mode("FT8");
    app.apply_program_tuning();
    assert_eq!((&*app.entry.band, &*app.entry.mode), ("80m", "SSB"));
    assert_eq!(
        (app.entry.live_band(), app.entry.live_mode()),
        ("10m", "FT8")
    );
    assert!(app.is_vfo_mode("FT8"));
    log_call(app, "SP9RIG");
    let qso = saved(app, "SP9RIG");
    assert_eq!((&*qso.band, &*qso.mode, qso.freq), ("80m", "SSB", None));

    app.leave_manual_time();
    assert_eq!((&*app.entry.band, &*app.entry.mode), ("10m", "FT8"));
    app.mirror_vfo_frequency(7_010_000);
    assert_eq!(app.entry.band, "40m");
}

/// Antena, lokator i referencje serii są widoczne i zmienne. Bieżąca antena nie trafia do
/// starego QSO, a zmiana serii nie rusza ustawień stacji.
#[tokio::test]
async fn v160_2c_the_station_of_the_series_is_separate_from_the_current_one() {
    use crate::core::station::TxState;
    let (mut desk, _) = desk().await;
    let app = &mut desk.app;
    app.config.station.gridsquare = "JO81".to_string();
    app.entry.my_refs.pota = "SP-0001".to_string();
    app.config.antenna_compare.write_my_antenna = true;
    let state = TxState {
        antenna: "Yagi".to_string(),
        ..TxState::default()
    };
    app.config.antenna_compare.states = vec![state.clone()];
    app.set_antenna_comparison(true);
    app.choose_tx_state(Some(state.name()));
    log_call(app, "SP9NOW");
    assert_eq!(saved(app, "SP9NOW").my_antenna.as_deref(), Some("Yagi"));

    app.enter_manual_time();
    set(app, "20261224", "1413");
    log_call(app, "SP9NIL");
    let qso = saved(app, "SP9NIL");
    assert_eq!(qso.my_antenna, None);
    assert_eq!(qso.my_gridsquare.as_deref(), Some("JO81"));
    assert_eq!(qso.my_pota_ref.as_deref(), Some("SP-0001"));

    write(&mut desk, "qso_entry_my_antenna", "Dipol 80 m");
    write(&mut desk, "qso_entry_my_locator", "jo70");
    write(&mut desk, "qso_entry_my_pota", "");
    let app = &mut desk.app;
    app.entry.my_refs.pota = "SP-0009".to_string();
    // Zmiana profilu stacji dotyczy pracy na żywo.
    app.config.station.pota_ref = Some("SP-0002".to_string());
    let profile = app.config.station.clone();
    app.config.station_profiles = vec![profile.clone()];
    app.activate_station_profile(&profile.id);
    for call in ["SP9TWO", "SP9SIX"] {
        log_call(app, call);
        let qso = saved(app, call);
        assert_eq!(qso.my_antenna.as_deref(), Some("Dipol 80 m"), "{call}");
        assert_eq!(qso.my_gridsquare.as_deref(), Some("JO70"), "{call}");
        assert_eq!(qso.my_pota_ref.as_deref(), Some("SP-0009"), "{call}");
    }
    app.leave_manual_time();
    assert_eq!(app.entry.my_refs.pota, "SP-0002");
    assert_eq!(app.config.station.gridsquare, "JO81");
    log_call(app, "SP9END");
    let qso = saved(app, "SP9END");
    assert_eq!(qso.my_antenna.as_deref(), Some("Yagi"));
    assert_eq!(qso.my_gridsquare.as_deref(), Some("JO81"));
}

/// Zaległe QSO nie idzie do PSK Reportera ani do N1MM, nie potwierdza prognozy i nie jest
/// podpowiedzią dla `SPOT`. Kolejka wysyłki i dyplomy działają jak dziś.
#[tokio::test]
async fn v160_2c_an_old_contact_is_not_announced_as_a_current_one() {
    use crate::core::propagation::BandOpeningStatus;
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (mut desk, _) = paper("20261224", "1413").await;
    let app = &mut desk.app;
    app.config.n1mm_broadcast_enabled = true;
    app.config.n1mm_broadcast_host = "127.0.0.1".to_string();
    app.config.n1mm_broadcast_port = socket.local_addr().unwrap().port();
    app.config.data_sources.psk_send.enabled = true;
    let history = &mut app.solar.propagation_history;
    history.record_forecast("20m", 12.0, 150, 2, 90, BandOpeningStatus::Open);
    let before = history.verified_count();

    app.entry.mode = "CW".to_string();
    log_call(app, "SP9OLD");
    assert!(app.hearing.sending.last.is_none(), "no PSK Reporter report");
    assert_eq!(app.solar.propagation_history.verified_count(), before);
    assert_eq!(app.entry.lookup.last_saved, None);
    assert!(app.is_worked_call("SP9OLD") || app.settle_log(SETTLE));

    app.leave_manual_time();
    log_call(app, "SP9NEW");
    assert!(app.hearing.sending.last.is_some());
    assert_eq!(app.solar.propagation_history.verified_count(), before + 1);
    assert_eq!(app.entry.lookup.last_saved.as_ref().unwrap().0, "SP9NEW");
    // Pierwszy pakiet N1MM to dopiero QSO na żywo.
    let mut buffer = [0; 4096];
    let received = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        socket.recv_from(&mut buffer),
    );
    let (length, _) = received.await.unwrap().unwrap();
    let packet = String::from_utf8_lossy(&buffer[..length]).to_string();
    assert!(
        packet.contains("SP9NEW") && !packet.contains("SP9OLD"),
        "{packet}"
    );
}

/// Sesja zawodów: zaległe QSO jest poza nią, dopóki operator nie zaznaczy inaczej, a zaznaczone
/// musi się mieścić w czasie sesji.
#[tokio::test]
async fn v160_2c_an_old_contact_enters_the_contest_only_when_asked() {
    let (mut desk, _) = desk().await;
    let app = &mut desk.app;
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    let session: &mut ContestSession = app.contest.session.as_mut().unwrap();
    session.started_at = now() - 3600;
    app.enter_manual_time();
    set(app, "20261226", "1130");
    log_call(app, "SP9OUT");
    let qso = saved(app, "SP9OUT");
    assert_eq!((qso.contest_id, qso.stx_string), (None, None));
    assert_eq!(app.contest.stx, 1, "no serial was used");

    let tree = desk.frame(Vec::new());
    let name = tr(key::MANUAL_TIME_CONTEST, Language::Pl);
    assert!(names(&tree).contains(&name.to_string()));
    let app = &mut desk.app;
    app.entry.manual.as_mut().unwrap().to_contest = true;
    log_call(app, "SP9INN");
    let qso = saved(app, "SP9INN");
    assert_eq!(qso.contest_id.as_deref(), Some("CQ-WPX-CW"));
    assert_eq!(app.contest.stx, 2);

    set(app, "20261224", "1130");
    errors(app);
    log_call(app, "SP9BAD");
    let outside = tr(key::MANUAL_TIME_CONTEST_OUTSIDE, Language::Pl);
    assert!(errors(app)[0].contains(outside));
    assert_eq!((count(app), app.contest.stx), (2, 2));
    assert_eq!(app.entry.callsign, "SP9BAD");
}

/// Ostrzega to samo QSO w granicach pięciu minut, a nie każda dawna łączność z tą stacją.
#[tokio::test]
async fn v160_2c_the_same_contact_is_noticed_before_the_save() {
    let (mut desk, _) = paper("20261224", "1413").await;
    log_call(&mut desk.app, "SP9TWN");
    assert!(desk.app.settle_log(SETTLE));
    let warned = |desk: &mut Desk| {
        desk.app.entry.callsign = "SP9TWN".to_string();
        desk.app.on_callsign_changed();
        let tree = desk.frame(Vec::new());
        let text = Msg::new(key::MANUAL_TIME_TWIN)
            .arg("when", "2026-12-24 14:13")
            .text(Language::Pl);
        let shown = tree.has_label(&format!("⚠ {text}"));
        assert_eq!(shown, status(&tree).contains(&text));
        assert_eq!(shown, tree.has_label("⚠ DUPE!"));
        shown
    };
    assert!(warned(&mut desk));
    set(&mut desk.app, "20261224", "1418");
    assert!(warned(&mut desk));
    set(&mut desk.app, "20261224", "1419");
    assert!(!warned(&mut desk));
    set(&mut desk.app, "20261224", "1413");
    desk.app.entry.band = "40m".to_string();
    assert!(!warned(&mut desk), "another band");
    desk.app.entry.band = "20m".to_string();
    set(&mut desk.app, "20261224", "1414");
    assert!(warned(&mut desk));
    desk.app.save_qso();
    assert_eq!(count(&desk.app), 2, "a warning does not block");
}

/// Polecenia pola znaku ustawiają pola wpisu, a radia nie ruszają. Split i spot są odmawiane.
#[tokio::test]
async fn v160_2c_entry_commands_set_only_the_fields() {
    let (mut desk, _) = paper("20261224", "1413").await;
    desk.focus_callsign();
    for (command, band, mode, mhz) in [
        ("7025.5", "40m", "CW", "7.0255"),
        ("+2", "40m", "CW", "7.0275"),
        ("SSB", "40m", "SSB", "7.0275"),
        ("80M", "80m", "SSB", ""),
        ("FT8", "80m", "FT8", ""),
    ] {
        desk.enter(command);
        let entry = &desk.app.entry;
        assert_eq!((&*entry.band, &*entry.mode), (band, mode), "{command}");
        assert_eq!(entry.manual.as_ref().unwrap().freq, mhz, "{command}");
        assert_eq!(entry.callsign, "", "{command}");
    }
    let refused = tr(key::MANUAL_TIME_REFUSED, Language::Pl);
    for command in ["SPLIT 3790", "NOSPLIT", "SPOT", "SPOT SP9ABC", "SPOTME"] {
        errors(&mut desk.app);
        desk.app.entry.callsign.clear();
        desk.enter(command);
        assert_eq!(errors(&mut desk.app), [refused], "{command}");
        assert!(!desk.app.gui.dialogs.send_spot_dialog.is_open, "{command}");
    }
    assert!(desk.sent().await.is_empty(), "nothing reached the radio");
    let entry = &desk.app.entry;
    assert_eq!((entry.live_band(), entry.live_mode()), ("20m", "CW"));
}

/// Klik w spot pyta o powrót. Zgoda czyści zaległy wpis i stroi, odmowa niczego nie zmienia.
#[tokio::test]
async fn v160_2c_a_spot_asks_before_it_goes_live() {
    let (mut desk, _) = paper("20261224", "1413").await;
    desk.app.entry.callsign = "SP9OLD".to_string();
    let spot = s9_spot("DL1NEW", 21_020.0, "CW");
    desk.app.tune_to_cluster_spot(&spot);
    assert_eq!(desk.sent().await, Vec::<String>::new());
    assert_eq!(desk.app.entry.callsign, "SP9OLD");
    assert!(desk.app.any_modal_open());
    desk.app.close_top_modal();
    assert!(desk.app.gui.dialogs.live_question.is_none());
    assert!(desk.app.entry.manual.is_some());

    desk.app.tune_to_cluster_spot(&spot);
    desk.app.go_live_and_continue();
    assert!(desk.app.entry.manual.is_none());
    assert_eq!(desk.app.entry.callsign, "DL1NEW");
    assert_eq!(desk.app.entry.band, "15m");
    assert!(!desk.sent().await.is_empty(), "the radio was tuned");
}

/// Okno zawodów i FLDigi też pytają, a okno spotu nie podpowiada zaległego znaku.
#[tokio::test]
async fn v160_2c_other_live_actions_ask_too() {
    let (mut desk, _) = paper("20261224", "1413").await;
    let app = &mut desk.app;
    app.entry.callsign = "SP9OLD".to_string();
    app.open_send_spot();
    assert_eq!(app.gui.dialogs.send_spot_dialog.dx_call, "");
    app.gui.dialogs.send_spot_dialog.is_open = false;
    app.fetch_from_fldigi();
    assert!(app.gui.dialogs.live_question.take().is_some());
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    app.contest.save_requested = true;
    s7_contest_frame(app);
    assert!(app.gui.dialogs.live_question.is_some(), "contest window");
    assert_eq!(count(app), 0);
    app.leave_manual_time();
    app.open_send_spot();
    assert_eq!(app.gui.dialogs.send_spot_dialog.dx_call, "SP9OLD");
}

/// Odpowiedź w WSJT-X nadaje, więc po zgodzie operator powtarza ją sam. QSO zapisane przez
/// WSJT-X ma własny czas i pasmo.
#[tokio::test]
async fn v160_2c_wsjtx_replies_ask_and_its_contacts_keep_their_time() {
    let Station {
        mut app,
        mut rx,
        _dir,
        ..
    } = station();
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    app.enter_manual_time();
    let number = super::callers::row(&app, "JA1XX").number;
    app.reply_to_caller(number);
    assert!(rx.try_recv().is_err(), "nothing was sent");
    assert!(app.gui.dialogs.live_question.is_some());
    app.go_live_and_continue();
    assert!(rx.try_recv().is_err(), "consent does not transmit");
    assert!(app.entry.manual.is_none());
    app.reply_to_caller(number);
    assert!(rx.try_recv().is_ok());

    app.enter_manual_time();
    let mut qso = QsoRecord::new("JA1XX", "20m", "FT8");
    qso.qso_date = "20261226".to_string();
    qso.time_on = "115900".to_string();
    app.handle_wsjtx_qso(qso);
    let qso = saved(&app, "JA1XX");
    assert_eq!((&*qso.qso_date, &*qso.time_on), ("20261226", "115900"));
    assert!(app.entry.manual.is_some());
}

/// Po 15 minutach bez wpisu jedno przypomnienie; program sam nie wraca na żywo.
#[tokio::test]
async fn v160_2c_one_reminder_after_a_quarter() {
    let (mut desk, clock) = paper("20261224", "1413").await;
    let app = &mut desk.app;
    errors(app);
    clock.advance(14 * 60);
    assert_eq!(app.remind_about_manual_time(clock.now().unix), Some(60));
    app.entry.callsign = "SP9OLD".to_string();
    app.on_callsign_changed();
    clock.advance(14 * 60);
    assert_eq!(app.remind_about_manual_time(clock.now().unix), Some(60));
    assert_eq!(errors(app), Vec::<String>::new());
    clock.advance(60);
    // Powiadomienia łączą taki sam tekst, więc każda kontrola jest zbierana osobno.
    let mut shown = Vec::new();
    for _ in 0..3 {
        assert_eq!(app.remind_about_manual_time(clock.now().unix), None);
        shown.extend(errors(app));
        clock.advance(3600);
    }
    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains("2026-12-24 14:13"), "{shown:?}");
    assert!(app.entry.manual.is_some());
}

/// Stan trybu jest napisany słowami w formularzu i w obu odmianach Mini HUD, razem z powrotem,
/// a czytnik ekranu dostaje ten sam tekst.
#[tokio::test]
async fn v160_2c_the_mode_is_always_visible_and_spoken() {
    for place in [Place::Form, Place::Hud, Place::HudBar] {
        let mut desk = Desk::new(place).await;
        desk.app.feeds.clock = ManualClock::at(now());
        for lang in Language::ALL {
            desk.app.gui.appearance.language = lang;
            desk.app.leave_manual_time();
            let tree = desk.frame(Vec::new());
            let back = tr(key::MANUAL_TIME_BACK, lang);
            assert!(!names(&tree).iter().any(|name| name.contains(back)));
            desk.app.enter_manual_time();
            desk.app.entry.manual.as_mut().unwrap().focus_date = false;
            set(&mut desk.app, "20261224", "1413");
            desk.focus_callsign();
            let tree = desk.frame(Vec::new());
            let bar = Msg::new(key::MANUAL_TIME_BAR)
                .arg("when", "2026-12-24 14:13")
                .text(lang);
            assert!(tree.has_label(&format!("🕒 {bar}")), "{place:?} {lang:?}");
            assert!(status(&tree).contains(&bar), "{place:?} {lang:?}");
            assert!(names(&tree).iter().any(|name| name.contains(back)));
            assert_eq!(tree.unnamed_controls().len(), 0, "{place:?} {lang:?}");
            for id in [DATE_ID, TIME_ID, FREQ_ID] {
                assert!(value(&tree, id).is_some(), "{place:?} {id}");
            }
        }
    }
}

/// Panel 340 px w każdym języku: nic nie jest ucięte, a uwagi nie przesuwają pól.
#[test]
fn v160_2c_manual_time_fits_a_narrow_panel_in_every_language() {
    let mut app = qso_form_test_app();
    app.feeds.clock = ManualClock::at(now());
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    app.enter_manual_time();
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let frame = |app: &mut SpLogApp| {
            let mut last = Vec::new();
            for _ in 0..3 {
                let size = egui::vec2(340.0, 1600.0);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| FORM(app, ui));
                out.textures_delta.clear();
                last.clear();
                for clipped in &out.shapes {
                    collect_text_shapes(&clipped.shape, &mut last);
                }
            }
            last
        };
        let save_at = |texts: &[(String, egui::Rect)]| {
            let save = format!("💾 {}", tr(key::QSO_SAVE, lang));
            let found = texts.iter().find(|(text, _)| *text == save);
            found.unwrap().1.min.y
        };
        let manual = app.entry.manual.as_mut().unwrap();
        manual.set(QsoMoment::from_adif("20261224", "0010").unwrap());
        manual.previous = None;
        manual.twin = None;
        manual.end.clear();
        let plain = frame(&mut app);
        let manual = app.entry.manual.as_mut().unwrap();
        manual.previous = QsoMoment::from_adif("20261224", "2350");
        manual.end = "0020".to_string();
        let asked = frame(&mut app);
        assert_eq!(save_at(&asked), save_at(&plain), "{lang:?}: next day");
        let ask = tr(key::MANUAL_TIME_NEXT_DAY, lang);
        assert!(asked.iter().any(|(text, _)| text == ask), "{lang:?}");
        app.entry.manual.as_mut().unwrap().freq = "x".to_string();
        let wrong = frame(&mut app);
        assert_eq!(save_at(&wrong), save_at(&plain), "{lang:?}: an error");
        app.entry.manual.as_mut().unwrap().freq.clear();
        for (text, rect) in plain.into_iter().chain(asked).chain(wrong) {
            assert!(rect.max.x <= 340.5, "{lang:?}: «{text}» {rect:?}");
        }
    }
}

/// Pasmo i emisja formularza są zapisywane tylko tam, gdzie decyduje operator. Radio pisze przez
/// `follow_band` i `follow_mode`, bo inaczej zmieniłoby zaległe QSO.
#[test]
fn v160_2c_the_radio_writes_the_form_only_through_follow() {
    for (file, source) in [
        ("app_cat.rs", include_str!("app_cat.rs")),
        ("app_async.rs", include_str!("app_async.rs")),
    ] {
        for line in source.lines() {
            let writes = ["entry.band = ", "entry.mode = ", "entry.mode.clone_from"];
            assert!(
                !writes.iter().any(|text| line.contains(text)) || line.contains("app."),
                "{file}: {line}"
            );
        }
    }
}
