// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dane korespondenta w formularzu (`v1.6.0` #2, `2A`): odpowiedź callbooka i dziennik nie
//! nadpisują operatora, zdjęcie nie zostaje przy innej stacji, znak z wtyczki działa jak znak
//! operatora, a API SOTA nie jest pytane.

use super::*;
use crate::core::callbook::CallbookData;

fn answer(call: &str, name: &str, qth: &str) -> CallbookData {
    CallbookData {
        callsign: call.into(),
        name: Some(name.into()),
        qth: Some(qth.into()),
        gridsquare: Some("JO90".into()),
        state: Some("MA".into()),
        qsl_manager: Some("M0MGR".into()),
        image_url: Some(format!("https://cdn.example.com/{call}.jpg")),
        ..Default::default()
    }
}

fn receive(app: &mut SpLogApp, data: CallbookData) {
    app.runtime.qrz_lookup_tx.send(data).unwrap();
    app.poll_qrz_lookup();
}

fn enter_call(app: &mut SpLogApp, call: &str) {
    app.entry.callsign = call.into();
    app.on_callsign_changed();
}

/// `F-MED-10`: odpowiedź z internetu nie zmienia pól wpisanych przez operatora, a puste wypełnia.
#[test]
fn v160_2a_f_med_10_an_online_answer_keeps_what_the_operator_typed() {
    let mut app = qso_form_test_app();
    enter_call(&mut app, "SP9AAA");
    app.entry.name = "Ania".into();
    app.entry.grid = "JO81".into();
    app.entry.state = "K".into();
    app.entry.qsl_manager = "SP9MGR".into();
    receive(&mut app, answer("SP9AAA", "Anna Maria", "Katowice"));
    assert_eq!(app.entry.name, "Ania");
    assert_eq!(app.entry.grid, "JO81");
    assert_eq!(app.entry.state, "K");
    assert_eq!(app.entry.qsl_manager, "SP9MGR");
    assert_eq!(app.entry.qth, "Katowice", "an empty field is filled");
}

/// `F-MED-10`: dane wpisane przez program dla tego samego znaku mogą zostać uzupełnione nowszymi,
/// a pole wyczyszczone przez operatora zostaje puste.
#[test]
fn v160_2a_f_med_10_only_own_values_are_refreshed_and_a_cleared_field_stays_empty() {
    let mut app = qso_form_test_app();
    enter_call(&mut app, "SP9AAA");
    receive(&mut app, answer("SP9AAA", "Anna", "Katowice"));
    app.entry.qth.clear();
    receive(&mut app, answer("SP9AAA", "Anna Maria", "Gliwice"));
    assert_eq!(
        app.entry.name, "Anna Maria",
        "the program refreshes its own value"
    );
    assert_eq!(app.entry.qth, "", "the operator cleared it");
    app.on_callsign_changed();
    assert_eq!(app.entry.qth, "");

    // Poprawka operatora na wartości programu też jest wpisem operatora.
    app.entry.name = "Ania".into();
    receive(&mut app, answer("SP9AAA", "Anna", "Gliwice"));
    assert_eq!(app.entry.name, "Ania");

    // Nowa stacja zaczyna od zera: puste pole znów wolno wypełnić.
    enter_call(&mut app, "SP9BBB");
    receive(&mut app, answer("SP9BBB", "Bogdan", "Opole"));
    assert_eq!(app.entry.qth, "Opole");
}

/// `F-MED-10`: ta sama zasada w gałęzi lokalnego callbooka (przycisk QRZ).
#[tokio::test]
async fn v160_2a_f_med_10_the_local_callbook_keeps_what_the_operator_typed() {
    use crate::core::reference::tables::{TableKind, UserTables, import_table};
    let mut app = qso_form_test_app();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("callbook.csv");
    let rows = "#splogbook-callbook,1\ncallsign,name,qth\nSP9AAA,Anna,Katowice\n";
    std::fs::write(&source, rows).unwrap();
    let root = dir.path().join("reference");
    import_table(&root, TableKind::Callbook, &source).unwrap();
    let tables = std::sync::Arc::new(std::sync::RwLock::new(UserTables::load(&root).0));
    app.services.local_callbook = crate::core::callbook::LocalCallbook::new()
        .with_user_tables(tables)
        .into();
    app.config.callbook_priority = vec![crate::core::callbook::CallbookSource::Local];
    app.entry.callsign = "SP9AAA".into();
    app.entry.name = "Ania".into();
    app.lookup_active_callsign_online();
    assert_eq!(app.entry.name, "Ania");
    assert_eq!(app.entry.qth, "Katowice");
}

/// `F-MED-10`: zdjęcie i okno zdjęcia dotyczą tylko bieżącego znaku.
#[test]
fn v160_2a_f_med_10_a_photo_never_stays_with_another_station() {
    let mut app = qso_form_test_app();
    let photo = |app: &SpLogApp| app.gui.dialogs.photo_viewer_dialog.photo_url.clone();
    enter_call(&mut app, "SP9AAA");
    receive(&mut app, answer("SP9AAA", "Anna", "Katowice"));
    let url = photo(&app).expect("a photo of the station");
    app.gui
        .dialogs
        .photo_viewer_dialog
        .open("SP9AAA", Some(url));

    // Zmiana znaku przy otwartym oknie: okno pokazuje nową stację bez zdjęcia.
    enter_call(&mut app, "SP9BBB");
    assert_eq!(photo(&app), None);
    assert!(app.gui.dialogs.photo_viewer_dialog.is_open);
    assert_eq!(app.gui.dialogs.photo_viewer_dialog.callsign, "SP9BBB");

    receive(&mut app, answer("SP9BBB", "Bogdan", "Opole"));
    assert_eq!(
        photo(&app).as_deref(),
        Some("https://cdn.example.com/SP9BBB.jpg")
    );
    // Wyczyszczenie znaku zamyka okno i zapomina zdjęcie.
    app.clear_qso_form();
    app.on_callsign_changed();
    assert_eq!(photo(&app), None);
    assert!(!app.gui.dialogs.photo_viewer_dialog.is_open);
}

/// Formularz czyszczony bez zmiany znaku w polu (zapis, `Esc`, zawody): zdjęcie znika najpóźniej
/// przy następnym rysowaniu okna.
#[test]
fn v160_2a_f_med_10_a_cleared_form_forgets_the_photo() {
    let mut app = qso_form_test_app();
    enter_call(&mut app, "SP9AAA");
    receive(&mut app, answer("SP9AAA", "Anna", "Katowice"));
    let dialog = &mut app.gui.dialogs.photo_viewer_dialog;
    dialog.open("SP9AAA", dialog.photo_url.clone());
    app.entry.clear();
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.show_photo_viewer(ui.ctx());
    });
    output.textures_delta.clear();
    assert_eq!(app.gui.dialogs.photo_viewer_dialog.photo_url, None);
    assert!(!app.gui.dialogs.photo_viewer_dialog.is_open);
}

/// `3.9`: znak ustawiony przez wtyczkę usuwa dane poprzedniej stacji, jak znak operatora.
#[test]
fn v160_2a_3_9_a_plugin_callsign_works_like_a_typed_one() {
    let mut app = qso_form_test_app();
    enter_call(&mut app, "SP9AAA");
    receive(&mut app, answer("SP9AAA", "Anna", "Katowice"));
    app.apply_qso_field("callsign", " sp6ina ");
    assert_eq!(app.entry.callsign, "SP6INA");
    assert_eq!(
        app.entry.name, "",
        "the name of the previous station is gone"
    );
    assert_eq!(app.entry.qth, "");
    assert_eq!(app.entry.grid, "");
    assert!(
        app.entry.active_prefix_info.is_some(),
        "the country follows the new callsign"
    );
    app.apply_qso_field("callsign", "");
    assert!(app.entry.active_prefix_info.is_none());
}

/// `3.9`: wtyczka, która w kółko ustawia znak, nie robi pętli: ten sam znak nic nie uruchamia, a
/// zmiana znaku nie wysyła do wtyczek żadnego zdarzenia.
#[test]
fn v160_2a_3_9_a_plugin_that_repeats_the_callsign_makes_no_loop() {
    let mut app = qso_form_test_app();
    app.config.qrz_auto_lookup = true;
    app.apply_qso_field("callsign", "SP6INA");
    let deadline = app.entry.lookup.debounce_until.expect("one lookup planned");
    app.entry.name = "Mariusz".into();
    for _ in 0..50 {
        app.apply_qso_field("callsign", "sp6ina");
    }
    assert_eq!(
        app.entry.lookup.debounce_until,
        Some(deadline),
        "the same callsign does not postpone or repeat the lookup"
    );
    assert_eq!(app.entry.name, "Mariusz");
    assert!(
        app.services.plugin_engine.drain_commands().is_empty(),
        "a change of the callsign gives plugins nothing to answer"
    );
    // Strażnik: żadna droga zmiany znaku nie woła haka wtyczki.
    let source = include_str!("app_lookup.rs").replace("\r\n", "\n");
    let start = source.find("pub fn on_callsign_changed").unwrap();
    let body = &source[start..start + source[start..].find("\n    }\n").unwrap()];
    assert!(!body.contains("plugin_engine"), "a hook here could loop");
}

/// Decyzja OWNER: `sota_lookup` z wtyczki odpowiada błędem i nie wysyła zapytania.
#[tokio::test]
async fn v160_2a_a_plugin_sota_lookup_says_that_sota_data_is_off() {
    use crate::core::i18n::{Language, key, tr};
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::Pl;
    app.trigger_sota_lookup("SP/BZ-001");
    app.poll_plugin_lookup();
    let toasts = &app.gui.chrome.toasts;
    let text = tr(key::SOTA_DATA_OFF, Language::Pl);
    assert!(
        toasts.iter().any(|toast| toast.message.contains(text)),
        "the plugin user sees why there is no answer"
    );
}
