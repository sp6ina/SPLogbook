// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Call History w oknie zawodów (`v1.6.0`, Bramka `#2`): wypełnianie wymiany, oznaczenie,
//! odwrotne szukanie, wczytanie i zapis pliku.

use super::entry_commands::{Desk, Place};
use super::*;
use crate::core::contest_session::OperatingMode;
use crate::core::i18n::{Language, key, tr};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::state::ToastSeverity;
use egui::{Key, Modifiers};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CQ_WW: &str = "CQ World Wide DX Contest (CW)";

/// Stanowisko w trwającej sesji zawodów `contest`.
async fn desk(contest: &str) -> Desk {
    let mut desk = Desk::new(Place::Contest).await;
    desk.app.contest.name = contest.to_string();
    desk.app.start_contest_session();
    settle(&mut desk);
    desk.focus_callsign();
    desk
}

/// Czeka na prace w tle i rysuje klatkę z ich wynikiem.
fn settle(desk: &mut Desk) -> A11yTree {
    let deadline = Instant::now() + Duration::from_secs(10);
    let _ = desk.app.settle_log(SETTLE);
    loop {
        desk.app.poll_call_history();
        let tree = desk.frame(Vec::new());
        let history = &desk.app.contest.history;
        if history.loading.is_none()
            && history.importing.is_none()
            && history.search.running.is_none()
        {
            return tree;
        }
        assert!(Instant::now() < deadline, "{history:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn write_file(desk: &Desk, text: &str) -> PathBuf {
    let folder = desk.app.paths.config_file_path.parent().unwrap();
    let path = folder.join("operator.txt");
    std::fs::write(&path, text).unwrap();
    path
}

fn import(desk: &mut Desk, text: &str) {
    let path = write_file(desk, text);
    desk.app.import_call_history(path);
    settle(desk);
}

/// Zapisuje dawne QSO zawodów `contest_id` z odebraną wymianą.
fn log_old(desk: &mut Desk, call: &str, contest_id: &str, date: &str, received: &str) {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = date.to_string();
    qso.time_on = "1200".to_string();
    qso.contest_id = Some(contest_id.to_string());
    qso.srx_string = Some(received.to_string());
    qso.journal_id = Some(desk.app.active_journal.id.clone());
    let outcome = desk
        .app
        .services
        .ingestor
        .ingest(qso, QsoOrigin::LanPeer)
        .unwrap();
    desk.app.apply_stored_qso(&outcome.qso);
    let _ = desk.app.settle_log(SETTLE);
}

/// Wpisuje znak i wychodzi z pola; zwraca wymianę.
fn call(desk: &mut Desk, call: &str) -> String {
    desk.focus_callsign();
    desk.key(Key::A, Modifiers::COMMAND);
    desk.type_text(call);
    desk.key(Key::Tab, Modifiers::NONE);
    desk.app.entry.exchange.clone()
}

fn spoken(desk: &mut Desk) -> String {
    let tree = desk.frame(Vec::new());
    let status = egui::Id::new("contest_exchange_history_status");
    let node = tree.node(status).expect("status region");
    node.value().unwrap_or_default().to_string()
}

#[tokio::test]
async fn v160_2a_the_exchange_is_filled_on_leaving_the_callsign() {
    let mut desk = desk(CQ_WW).await;
    import(
        &mut desk,
        "!!Order!!,Call,Name,CqZone,Club\nSP6ABC,Jan,15,SPDXC\nSP6ABD,,15,\n",
    );
    // `Tab`.
    assert_eq!(call(&mut desk, "sp6abc"), "599 15");
    let text = spoken(&mut desk);
    assert!(
        text.contains(tr(key::CALL_HISTORY_FROM_FILE, Language::Pl)),
        "{text}"
    );
    assert!(text.contains("Name: Jan · Club: SPDXC"), "{text}");
    // Zapis kończy oznaczenie.
    desk.key(Key::Enter, Modifiers::NONE);
    let saved = desk.saved();
    assert_eq!((saved.len(), saved[0].cqz), (1, Some(15)));
    assert_eq!(saved[0].srx_string.as_deref(), Some("15"));
    assert_eq!(spoken(&mut desk), "");
    // `Spacja` przechodzi do wymiany i nie trafia do znaku.
    desk.focus_callsign();
    desk.type_text("SP6ABD");
    desk.frame(vec![
        key_press(Key::Space, Modifiers::NONE),
        egui::Event::Text(" ".to_string()),
    ]);
    desk.frame(Vec::new());
    desk.frame(Vec::new());
    assert_eq!(desk.app.entry.callsign, "SP6ABD");
    assert_eq!(desk.app.entry.exchange, "599 15");
    assert!(
        desk.ctx
            .memory(|m| m.has_focus(egui::Id::new("contest_entry_exchange")))
    );
    // Odebrany raport 579: tekst operatora zostaje.
    desk.app.entry.exchange = "579 14".to_string();
    let text = spoken(&mut desk);
    assert!(text.contains("strefa CQ: 15"), "{text}");
    assert!(!text.contains(tr(key::CALL_HISTORY_FROM_FILE, Language::Pl)));
    desk.key(Key::Enter, Modifiers::NONE);
    assert_eq!(desk.saved().len(), 2, "a difference does not block the QSO");
}

/// W poleceniu spacja jest spacją.
#[tokio::test]
async fn v160_2a_space_in_a_command_stays_in_the_callsign_field() {
    let mut desk = desk(CQ_WW).await;
    desk.type_text("UP");
    desk.type_text(" ");
    desk.type_text("2");
    assert_eq!(desk.app.entry.callsign, "UP 2");
    assert!(desk.has_callsign_focus());
}

/// Bez pliku działa własny dziennik: ostatnie QSO w tych samych zawodach.
#[tokio::test]
async fn v160_2a_the_own_log_of_the_same_contest_goes_first() {
    let mut desk = desk(CQ_WW).await;
    log_old(&mut desk, "K1ABC", "CQ-WW-CW", "20231125", "4");
    log_old(&mut desk, "K1ABC", "CQ-WW-CW", "20251129", "5");
    log_old(&mut desk, "K1ABC", "CQ-WW-SSB", "20261024", "3");
    assert_eq!(call(&mut desk, "K1ABC"), "599 5");
    assert!(spoken(&mut desk).contains(tr(key::CALL_HISTORY_FROM_LOG, Language::Pl)));
    import(&mut desk, "!!Order!!,Call,CqZone\nK1ABC,3\n");
    desk.app.entry.clear();
    assert_eq!(call(&mut desk, "K1ABC"), "599 5");
    let text = spoken(&mut desk);
    assert!(text.contains("strefa CQ: 3"), "the file differs: {text}");
}

#[tokio::test]
async fn v160_2a_the_text_of_the_operator_is_never_changed() {
    let mut desk = desk(CQ_WW).await;
    import(
        &mut desk,
        "!!Order!!,Call,CqZone\nSP6ABC,15\nK1ABC,5\nSP6ABD,15\n",
    );
    desk.app.entry.exchange = "599 14".to_string();
    assert_eq!(call(&mut desk, "SP6ABC"), "599 14");
    // Zmiana znaku usuwa tylko to, co wpisała historia.
    assert_eq!(call(&mut desk, "K1ABC"), "599 14");
    desk.app.entry.exchange.clear();
    assert_eq!(call(&mut desk, "SP6ABC"), "599 15");
    assert_eq!(call(&mut desk, "K1ABC"), "599 5");
    assert_eq!(call(&mut desk, "K9ZZZ"), "");
    // Poprawiona wymiana należy do operatora.
    assert_eq!(call(&mut desk, "K1ABC"), "599 5");
    desk.app.entry.exchange = "599 4".to_string();
    assert_eq!(call(&mut desk, "SP6ABC"), "599 4");
    // Pole wyczyszczone przez operatora zostaje puste.
    desk.app.entry.exchange.clear();
    desk.focus_callsign();
    desk.key(Key::Tab, Modifiers::NONE);
    assert_eq!(desk.app.entry.exchange, "");
}

#[tokio::test]
async fn v160_2a_a_portable_station_gets_its_place_only_as_a_hint() {
    let mut desk = desk(CQ_WW).await;
    import(
        &mut desk,
        "!!Order!!,Call,CqZone\nSP6ABC,15\nK1ABC/7,3\nK1ABC,5\n",
    );
    assert_eq!(call(&mut desk, "SP6ABC/P"), "");
    let text = spoken(&mut desk);
    let place = tr(key::CALL_HISTORY_OTHER_PLACE, Language::Pl);
    assert!(text.contains(&format!("strefa CQ: 15 ({place})")), "{text}");
    // Dokładny znak ma pierwszeństwo.
    assert_eq!(call(&mut desk, "K1ABC/7"), "599 3");
}

/// Numeru historia nie zna, więc niczego nie wpisuje przed nim ani za nim.
#[tokio::test]
async fn v160_2a_nothing_is_filled_in_a_serial_number_contest() {
    let mut desk = desk("CQ WPX Contest (CW)").await;
    log_old(&mut desk, "K1ABC", "CQ-WPX-CW", "20250524", "123");
    assert_eq!(call(&mut desk, "K1ABC"), "");
}

#[tokio::test]
async fn v160_2a_a_file_is_checked_copied_and_assigned() {
    let mut desk = desk(CQ_WW).await;
    import(
        &mut desk,
        "# CQWWCW\n# CQWWSSB\n# LOCALNAME\n!!Special!!\n!!Order!!,Call,CqZone,Club\n\
         SP6ABC,15,A\nNOT A CALL,15\nSP6ABC,15,B\n",
    );
    let files = &desk.app.config.call_history_files;
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(files["CQ-WW-SSB"], files["CQ-WW-CW"]);
    let folder = desk.app.paths.config_file_path.parent().unwrap();
    let copy = folder.join("call_history").join(&files["CQ-WW-CW"]);
    let stored = std::fs::read_to_string(&copy).unwrap();
    assert!(stored.contains("Club"));
    let config = AppConfig::load_from_file(&desk.app.paths.config_file_path).unwrap();
    assert_eq!(
        config.call_history_files,
        desk.app.config.call_history_files
    );

    // Podsumowanie w oknie zawodów, w każdym języku bez pustych miejsc.
    for lang in Language::ALL {
        desk.app.gui.appearance.language = lang;
        let app = &mut desk.app;
        let render = |app: &mut SpLogApp, events| {
            crate::gui::a11y::audit::capture(&egui::Context::default(), events, |ui| {
                app.render_call_history_section(ui);
            })
        };
        let _ = render(app, Vec::new());
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        let mut events = Vec::new();
        for _ in 0..30 {
            let tree = crate::gui::a11y::audit::capture(&ctx, events, |ui| {
                app.render_call_history_section(ui);
            });
            let title = tr(key::CALL_HISTORY_TITLE, lang);
            events = if texts.is_empty() && tree.label_texts().is_empty() {
                tree.click_events(title)
            } else {
                Vec::new()
            };
            texts = tree.label_texts();
        }
        let text = texts.join("\n");
        assert!(text.contains("Club") && text.contains("Special"), "{text}");
        assert!(!text.contains(['{', '}']), "{lang:?}: {text}");
    }
    desk.app.gui.appearance.language = Language::Pl;

    // Zły plik nie zastępuje dobrego.
    import(&mut desk, "<html><body>not found</body></html>");
    assert_eq!(desk.last_toast().0, ToastSeverity::Error);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), stored);
    assert_eq!(call(&mut desk, "SP6ABC"), "599 15");
}

/// Dane są w pamięci tylko podczas sesji i wracają po jej wznowieniu.
#[tokio::test]
async fn v160_2a_the_history_lives_only_during_a_session() {
    let mut desk = desk(CQ_WW).await;
    import(&mut desk, "!!Order!!,Call,CqZone\nSP6ABC,15\n");
    assert!(desk.app.contest.history.data.is_some());
    desk.app.end_contest_session();
    settle(&mut desk);
    assert!(desk.app.contest.history.data.is_none());
    desk.app.resume_contest_session();
    settle(&mut desk);
    let data = desk.app.contest.history.data.as_ref().unwrap();
    assert_eq!(data.file.len(), 1);
    // Brak kopii: program mówi o tym, a własny dziennik działa dalej.
    log_old(&mut desk, "K1ABC", "CQ-WW-CW", "20251129", "5");
    let folder = desk.app.paths.config_file_path.parent().unwrap();
    std::fs::remove_dir_all(folder.join("call_history")).unwrap();
    desk.app.contest.history.key = None;
    settle(&mut desk);
    assert!(matches!(desk.app.contest.history.report, Some(Err(_))));
    assert_eq!(call(&mut desk, "K1ABC"), "599 5");
}

#[tokio::test]
async fn v160_2a_the_exchange_finds_the_station() {
    let mut desk = desk("CQ World Wide DX Contest (RTTY)").await;
    let contest = desk.app.active_contest_session().unwrap();
    let contest = contest.contest_id.clone();
    log_old(&mut desk, "K3LOG", &contest, "20250927", "05 CT");
    desk.app.contest.history.key = None;
    import(
        &mut desk,
        "!!Order!!,Call,CqZone,State\nK1ABC,5,CT\nK2ABC,5,NY\nK3LOG,5,CT\n",
    );
    let found = |desk: &Desk| -> Vec<String> {
        let matches = desk.app.contest.history.search.matches.iter();
        matches.map(|m| m.call.clone()).collect()
    };
    desk.app.entry.exchange = "599 5".to_string();
    settle(&mut desk);
    assert!(found(&desk).is_empty(), "one element is not enough");
    desk.app.entry.exchange = "599 5 CT".to_string();
    settle(&mut desk);
    let tree = settle(&mut desk);
    assert_eq!(found(&desk), ["K3LOG", "K1ABC"], "the own log goes first");
    let click = tree.click_events("K1ABC");
    desk.frame(click);
    assert_eq!(desk.app.entry.callsign, "K1ABC");
    assert_eq!(desk.app.entry.exchange, "599 5 CT", "typed by the operator");
    // QSO zapisane w tej sesji też jest historią.
    desk.app.entry.clear();
    desk.focus_callsign();
    desk.type_text("K5NEW");
    desk.key(Key::Tab, Modifiers::NONE);
    desk.enter("599 4 TX");
    assert_eq!(desk.saved().len(), 2);
    desk.app.entry.exchange = "599 4 TX".to_string();
    settle(&mut desk);
    settle(&mut desk);
    assert_eq!(found(&desk), ["K5NEW"]);
}

/// Plik zapisany z dziennika, wczytany w innym dzienniku, daje te same wymiany.
#[tokio::test]
async fn v160_2a_a_file_from_the_log_can_be_loaded_again() {
    let mut first = desk(CQ_WW).await;
    log_old(&mut first, "SP6ABC", "CQ-WW-CW", "20251129", "15");
    log_old(&mut first, "K1ABC", "CQ-WW-CW", "20251129", "5");
    log_old(&mut first, "K2ABC", "CQ-WW-SSB", "20251025", "5");
    let folder = first.app.paths.config_file_path.parent().unwrap();
    let path = folder.join("from_log.txt");
    first.app.export_call_history(path.clone());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        "# CQWWCW\r\n!!Order!!,Call,CqZone\r\nK1ABC,5\r\nSP6ABC,15\r\n"
    );
    let mut second = desk(CQ_WW).await;
    import(&mut second, &text);
    assert_eq!(call(&mut second, "SP6ABC"), "599 15");
    assert_eq!(call(&mut second, "K1ABC"), "599 5");
    assert_eq!(call(&mut second, "K2ABC"), "");
}

/// Wymiana z historii nie jest jeszcze odebrana: ESM najpierw nadaje swoją część łączności,
/// a dopiero potem zapisuje QSO.
#[tokio::test]
async fn v160_2a_esm_does_not_log_an_exchange_that_only_the_history_knows() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut desk = desk(CQ_WW).await;
    import(&mut desk, "!!Order!!,Call,CqZone\nSP6ABC,15\n");
    let app = &mut desk.app;
    app.config.station.callsign = "SP6INA".to_string();
    app.config.cw.keyer.standalone_key = true;
    let (host, mut device) = tokio::io::duplex(512);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));
    let mut greeting = [0u8; 2];
    device.read_exact(&mut greeting).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 11];
    device.read_exact(&mut setup).await.unwrap();

    for (mode, first, second) in [
        (OperatingMode::Run, "SP6ABC 5NN 001 ", "TU SP6INA TEST "),
        (OperatingMode::SearchAndPounce, "SP6INA ", "SP6ABC 5NN 001 "),
    ] {
        app.set_contest_mode(mode);
        app.entry.clear();
        app.contest.history.fill = None;
        app.contest.history.sent_to.clear();
        app.entry.callsign = "SP6ABC".to_string();
        app.fill_exchange_from_history();
        assert_eq!(app.entry.exchange, "599 15");
        assert!(!app.contest_enter(), "{mode:?}: nothing was sent yet");
        s7_sent(&mut device, first).await;
        assert!(app.contest_enter(), "{mode:?}");
        s7_sent(&mut device, second).await;
    }
}
