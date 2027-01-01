// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! FLDigi w aplikacji (`v1.6.0` #4, `4A` commit 6): zapis QSO, pobieranie pól do formularza,
//! ustawienia. Odczyty są podane wprost, a odbiornik QSO stoi na wolnym porcie pętli zwrotnej.

use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::i18n::{Key, Language, key, tr};
use crate::core::station::FldigiSettings;
use crate::digital::fldigi_link::{
    FldigiLog, FldigiLogListener, FldigiReading, FldigiTrx, qso_from_datagram,
};
use crate::gui::fldigi_panel::{render_questions, settings, status_text};
use crate::gui::state::fldigi::FormField;

fn en(name: Key) -> &'static str {
    tr(name, Language::En)
}

/// FLDigi ma w oknie wpisu K1ABC, bez raportu odebranego.
fn reading() -> FldigiReading {
    FldigiReading {
        connected: true,
        version: Some("4.2.13".to_string()),
        frequency_hz: Some(14_070_500),
        mode: Some("BPSK31".to_string()),
        trx: Some(FldigiTrx::Receiving),
        log: FldigiLog {
            call: Some("k1abc".to_string()),
            name: Some("Ann".to_string()),
            qth: Some("Boston".to_string()),
            locator: Some("FN42".to_string()),
            rst_sent: Some("579".to_string()),
            rst_rcvd: None,
        },
        ..FldigiReading::default()
    }
}

fn app() -> (tempfile::TempDir, Box<SpLogApp>) {
    let (dir, mut app) = s7_app();
    app.gui.appearance.language = Language::En;
    app.digital.fldigi.reading = reading();
    (dir, app)
}

fn toasts(app: &mut SpLogApp) -> Vec<String> {
    let toasts = std::mem::take(&mut app.gui.chrome.toasts);
    toasts.iter().map(|toast| toast.message.clone()).collect()
}

fn asked(app: &SpLogApp) -> Vec<FormField> {
    let fetch = app.digital.fldigi.fetch.iter();
    fetch
        .flat_map(|fetch| fetch.questions.iter().map(|(field, _)| *field))
        .collect()
}

#[tokio::test]
async fn v160_4a_an_empty_form_takes_everything_fldigi_has() {
    let (_dir, mut app) = app();
    app.fetch_from_fldigi();
    let entry = &app.entry;
    let filled = [
        &entry.callsign,
        &entry.band,
        &entry.mode,
        &entry.name,
        &entry.qth,
        &entry.grid,
        &entry.rst_sent,
    ];
    assert_eq!(
        filled,
        ["K1ABC", "20m", "PSK31", "Ann", "Boston", "FN42", "579"]
    );
    assert_eq!(asked(&app), []);
    // Raportu odebranego FLDigi nie ma: program mówi, że w formularzu zostaje domyślny.
    let text = toasts(&mut app).join("\n");
    let name = en(key::QSO_RST_RCVD);
    assert!(text.contains(name) && text.contains("599"), "{text}");
    assert!(!text.contains(en(key::QSO_RST_SENT)), "{text}");
}

#[tokio::test]
async fn v160_4a_filled_fields_change_only_after_a_yes() {
    let (_dir, mut app) = app();
    app.entry.callsign = "K1ABC".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "PSK31".to_string();
    app.entry.name = "Anna".to_string();
    app.entry.rst_sent = "449".to_string();
    app.fetch_from_fldigi();
    assert_eq!(app.entry.name, "Anna");
    assert_eq!(app.entry.rst_sent, "449");
    assert_eq!(app.entry.qth, "Boston", "an empty field is filled");
    assert_eq!(asked(&app), [FormField::Name, FormField::RstSent]);

    app.answer_fldigi(FormField::Name, false);
    app.answer_fldigi(FormField::RstSent, true);
    assert_eq!(
        (app.entry.name.as_str(), app.entry.rst_sent.as_str()),
        ("Anna", "579")
    );
    assert!(app.digital.fldigi.fetch.is_none());
}

/// Dane z FLDigi opisują inną stację niż formularz: najpierw pytanie o znak.
#[tokio::test]
async fn v160_4a_another_callsign_is_asked_about_first() {
    let (_dir, mut app) = app();
    app.entry.callsign = "SP9ABC".to_string();
    app.fetch_from_fldigi();
    assert_eq!(asked(&app), [FormField::Call]);
    assert_eq!((app.entry.name.as_str(), app.entry.qth.as_str()), ("", ""));
    app.answer_fldigi(FormField::Call, false);
    assert_eq!(app.entry.callsign, "SP9ABC");
    assert_eq!(app.entry.name, "");

    app.fetch_from_fldigi();
    app.answer_fldigi(FormField::Call, true);
    assert_eq!(
        (app.entry.callsign.as_str(), app.entry.name.as_str()),
        ("K1ABC", "Ann")
    );

    // Pytania o jedną stację nie dotyczą następnej.
    app.entry.name = "Bob".to_string();
    app.fetch_from_fldigi();
    assert!(asked(&app).contains(&FormField::Name));
    app.entry.callsign = "DL1AA".to_string();
    app.poll_fldigi();
    assert_eq!(asked(&app), []);
}

#[tokio::test]
async fn v160_4a_nothing_is_fetched_without_a_connection_or_a_callsign() {
    let (_dir, mut app) = app();
    let before = (app.entry.callsign.clone(), app.entry.mode.clone());
    app.digital.fldigi.reading.log.call = None;
    app.fetch_from_fldigi();
    app.digital.fldigi.reading.connected = false;
    app.fetch_from_fldigi();
    assert_eq!((app.entry.callsign.clone(), app.entry.mode.clone()), before);
    let expected = [key::FLDIGI_NO_CALL, key::FLDIGI_NOT_CONNECTED].map(en);
    assert_eq!(toasts(&mut app), expected);
}

const RECORD: &str = "<FREQ:9>14.070500<CALL:5>K1ABC<MODE:3>PSK<SUBMODE:5>PSK31<QSO_DATE:8>20260102<TIME_ON:4>1015<BAND:3>20m<EOR>";

/// QSO z FLDigi przychodzi przez gniazdo, zapisuje się raz i ma pochodzenie „FLDigi”.
#[tokio::test]
async fn v160_4a_a_fldigi_qso_is_logged_once() {
    let (_dir, mut app) = app();
    let listener = FldigiLogListener::start(0).unwrap();
    let address = listener.address;
    app.digital.fldigi.log = Some(listener);
    let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let undated = RECORD.replace("<QSO_DATE:8>20260102", "");
    for record in [RECORD, RECORD, &undated] {
        sender.send_to(record.as_bytes(), address).unwrap();
    }
    let mut seen = Vec::new();
    for _ in 0..500 {
        app.poll_fldigi();
        seen.extend(toasts(&mut app));
        if seen.len() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let text = |name| Msg::new(name).arg("call", "K1ABC").text(Language::En);
    let lost = en(key::FLDIGI_UNREADABLE).to_string();
    let expected = [text(key::FLDIGI_SAVED), text(key::FLDIGI_DUPLICATE), lost];
    assert_eq!(seen, expected);
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 1);
    assert_eq!(QsoOrigin::Fldigi.change_origin(), ChangeOrigin::Fldigi);
}

/// QSO w czasie zawodów należy do sesji, jak QSO z WSJT-X.
#[tokio::test]
async fn v160_4a_a_fldigi_qso_belongs_to_the_running_contest() {
    let (_dir, mut app) = app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    let qso =
        qso_from_datagram(&RECORD.replace("<MODE:3>PSK<SUBMODE:5>PSK31", "<MODE:2>CW")).unwrap();
    app.handle_fldigi_qso(qso);
    assert!(app.settle_log(SETTLE));
    let kept = rows(&mut app);
    assert_eq!(kept[0].contest_id.as_deref(), Some("CQ-WPX-CW"));
}

/// Rekord bez częstotliwości i raportów zapisuje się, a niczego program nie zmyśla. Bez daty,
/// godziny albo znaku to nie jest QSO.
#[tokio::test]
async fn v160_4a_an_incomplete_fldigi_qso_says_what_is_missing() {
    let (_dir, mut app) = app();
    let qso = qso_from_datagram(&RECORD.replace("<FREQ:9>14.070500", "")).unwrap();
    assert_eq!(qso.freq, None);
    app.handle_fldigi_qso(qso);
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 1);
    let kept = rows(&mut app);
    assert_eq!(kept[0].freq, None);
    assert_eq!(
        (kept[0].rst_sent.as_str(), kept[0].rst_rcvd.as_str()),
        ("", "")
    );
    for missing in ["<CALL:5>K1ABC", "<QSO_DATE:8>20260102", "<TIME_ON:4>1015"] {
        let text = RECORD.replace(missing, "");
        assert!(qso_from_datagram(&text).is_none(), "{missing}");
    }
}

#[tokio::test]
async fn v160_4a_fldigi_is_off_by_default_and_leaves_nothing_running() {
    let (_dir, mut app) = app();
    let old: AppConfig = serde_json::from_str("{}").unwrap_or_default();
    assert_eq!(old.fldigi, FldigiSettings::default());
    assert!(!old.fldigi.read && !old.fldigi.log);
    app.restart_fldigi();
    let state = &app.digital.fldigi;
    assert!(state.reader.is_none() && state.log.is_none());

    // Zajęty port: jasny problem zamiast cichego braku QSO.
    let busy = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    app.config.fldigi.log = true;
    app.config.fldigi.log_port = busy.local_addr().unwrap().port();
    app.restart_fldigi();
    assert!(app.digital.fldigi.log.is_none());
    assert!(app.digital.fldigi.log_problem.is_some());
    drop(busy);
    app.restart_fldigi();
    let address = app.digital.fldigi.log.as_ref().unwrap().address;
    // `D-09-MED-01`: zmiana innego ustawienia nie gubi odbioru na tym samym porcie.
    for _ in 0..3 {
        app.restart_fldigi();
        let state = &app.digital.fldigi;
        assert!(state.log.is_some(), "{:?}", state.log_problem);
    }
    app.stop_fldigi();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        std::net::UdpSocket::bind(address).is_ok(),
        "the port is free again"
    );
}

/// Stan jest nazwany słowami, a ustawienia i pytania mają nazwy w każdym języku.
#[tokio::test]
async fn v160_4a_the_fldigi_settings_and_questions_are_named() {
    let (_dir, mut app) = app();
    app.entry.callsign = "K1ABC".to_string();
    app.entry.name = "Anna".to_string();
    app.fetch_from_fldigi();
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        for view in [
            (|app: &mut SpLogApp, ui: &mut egui::Ui| settings(app, ui)) as fn(&mut _, &mut _),
            |app, ui| render_questions(app, ui.ctx()),
        ] {
            let tree = v150_settle(&egui::Context::default(), &mut app, view);
            assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        }
    }
    let state = &mut app.digital.fldigi;
    assert_eq!(status_text(state, Language::En), en(key::FLDIGI_READ_OFF));
    let client = crate::digital::fldigi::FldigiClient::new("127.0.0.1", 1);
    state.reader = Some(crate::digital::fldigi_link::FldigiReader::start(client));
    let text = status_text(state, Language::En);
    for part in ["4.2.13", "14.070 MHz", "BPSK31", en(key::FLDIGI_RECEIVES)] {
        assert!(text.contains(part), "{text}");
    }
    app.stop_fldigi();
}
