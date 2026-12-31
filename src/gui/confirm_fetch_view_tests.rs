// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::seeded_file_app;
use crate::cloud::confirm_fetch::{FetchDone, FetchEndpoints};
use crate::core::confirm_sync::{
    ConfirmService, FullReason, NearQso, Pending, PendingReason, RemoteConfirmation, Since,
};
use crate::core::database::confirm_match::{
    Applied, ConfirmScope, Difference, Fill, Gain, NewConfirmation,
};
use crate::core::i18n::Language;
use crate::core::qso::QsoRecord;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::SpLogApp;
use crate::gui::confirm_fetch_view::Recheck;
use crate::gui::state::SyncTab;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn app(dir: &std::path::Path) -> SpLogApp {
    let mut app = seeded_file_app(dir, &[("DEFAULT", 0)]);
    app.gui.appearance.language = Language::En;
    app.start_confirmations(dir);
    app
}

fn add(app: &SpLogApp, call: &str, time: &str) -> i64 {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261201".into();
    qso.time_on = time.into();
    qso.journal_id = Some(app.active_journal.id.clone());
    let added = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    added.unwrap()
}

fn read(app: &SpLogApp, id: i64) -> QsoRecord {
    let found = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id));
    found.unwrap().unwrap()
}

fn confirmation(call: &str, time: &str) -> RemoteConfirmation {
    RemoteConfirmation {
        callsign: call.into(),
        band: "20m".into(),
        mode: "CW".into(),
        qso_date: "20261201".into(),
        time_on: Some(time.into()),
        ..RemoteConfirmation::default()
    }
}

fn done(app: &SpLogApp, applied: Applied) -> FetchDone {
    FetchDone {
        scope: ConfirmScope {
            service: ConfirmService::Lotw,
            journal: app.active_journal.id.clone(),
            journal_call: "SP6INA".into(),
        },
        since: Since::Everything(FullReason::First),
        received: 3,
        refused: 1,
        applied,
        overflow: false,
        partial: None,
    }
}

fn frame(app: &mut SpLogApp) -> A11yTree {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 1000.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

/// Wszystkie napisy klatki, także na przyciskach.
fn words(tree: &A11yTree) -> String {
    let mut words = tree.label_texts();
    words.extend(tree.names_with_role(egui::accesskit::Role::Button));
    words.join("\n")
}

fn pump(app: &mut SpLogApp, what: &str, ready: impl Fn(&SpLogApp) -> bool) {
    let start = Instant::now();
    loop {
        app.drain_log_deltas();
        app.poll_online_sync_logs();
        if ready(app) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Wynik to lista: co nowego i co daje, co bez pary i dlaczego, co można uzupełnić.
#[test]
fn v160_4b_the_result_window_lists_gains_reasons_and_fills() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let id = add(&app, "K1AA", "1200");
    let near = add(&app, "K2BB", "0900");
    let applied = Applied {
        new: vec![NewConfirmation {
            qso_id: id,
            callsign: "K1AA".into(),
            band: "20m".into(),
            mode: "CW".into(),
            qso_date: "20261201".into(),
            gains: vec![Gain::Country(291), Gain::Zone(5)],
            credit: Some("DXCC".into()),
        }],
        known: 2,
        pending: vec![Pending {
            confirmation: confirmation("K2BB", "1200"),
            reason: PendingReason::OtherTime,
            near: Some(NearQso {
                qso_id: near,
                band: "20m".into(),
                mode: "CW".into(),
                qso_date: "20261201".into(),
                time_on: "0900".into(),
            }),
        }],
        other_calls: [("SN6A".to_string(), 4)].into(),
        fills: vec![Fill {
            qso_id: id,
            callsign: "K1AA".into(),
            field: "cqz".into(),
            value: "5".into(),
            before: serde_json::Value::Null,
        }],
        differences: vec![Difference {
            qso_id: id,
            callsign: "K1AA".into(),
            field: "state".into(),
            ours: "CT".into(),
            theirs: "MA".into(),
        }],
    };
    let result = done(&app, applied);
    app.finish_confirm_fetch(ConfirmService::Lotw, Ok(result));
    let text = words(&frame(&mut app));
    for expected in [
        "new confirmations 1, already known 2, without a QSO 1",
        "new country:",
        "new CQ zone: 5",
        "credited by ARRL: DXCC",
        "different time; the journal has: 20261201 0900, 20m, CW",
        "Correct the QSO with K2BB",
        "K1AA  CQZ: 5",
        "Fill the empty fields: 1",
        "STATE: journal CT, service MA",
        "SN6A (4)",
        "Records that could not be read: 1",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }

    // Uzupełnienie jest jednym działaniem i da się cofnąć.
    app.fill_from_result();
    assert_eq!(read(&app, id).cqz, Some(5));
    let left = app.online.confirm.result.as_ref().unwrap();
    assert_eq!(left.done.as_ref().unwrap().applied.fills.len(), 0);
    app.perform_undo();
    assert_eq!(read(&app, id).cqz, None);

    // Wynik innego dziennika tylko do odczytu.
    app.online.confirm.result.as_mut().unwrap().journal = "OTHER".into();
    let tree = frame(&mut app);
    assert!(words(&tree).contains("This list is for the log OTHER"));
    assert!(!tree.has_label("Correct the QSO with K2BB"));
}

/// Pobór z okna: polecenia, znacznik w zakładce, a QSO dopisane później dostaje potwierdzenie.
#[tokio::test(flavor = "multi_thread")]
async fn v160_4b_a_download_from_the_window_and_a_qso_added_later() {
    use std::io::{Read as _, Write as _};
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    add(&app, "K1AA", "1200");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    app.online.confirm.endpoints =
        FetchEndpoints::fake(&format!("http://{}", listener.local_addr().unwrap()));
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0_u8; 4096]);
        let record = |call: &str| {
            format!(
                "<CALL:4>{call}<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20261201<TIME_ON:4>1200\
                 <QSL_RCVD:1>Y<eor>\n"
            )
        };
        let body = format!(
            "<APP_LoTW_LASTQSL:10>2026-12-02\n<APP_LoTW_NUMREC:1>2\n<eoh>\n{}{}<APP_LoTW_EOF>",
            record("K1AA"),
            record("K2BB")
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::Lotw;
    let tree = frame(&mut app);
    for label in [
        "Get everything again",
        "Get new ones when the program starts, at most once a day",
    ] {
        assert!(tree.has_label(label), "{label}");
    }
    assert!(words(&tree).contains("Nothing downloaded yet"));

    // Bez danych logowania nic nie rusza.
    app.start_confirm_fetch(ConfirmService::Lotw, false);
    assert!(!app.online.lotw_download_busy.load(Ordering::SeqCst));
    app.config.lotw_username = "sp6ina".into();
    app.config.lotw_password = "TEST_ONLY".into();
    app.start_confirm_fetch(ConfirmService::Lotw, false);
    pump(&mut app, "fetched", |app| {
        app.online.confirm.result.is_some()
    });
    let summary = app
        .online
        .confirm
        .summary_for(ConfirmService::Lotw)
        .unwrap();
    assert_eq!((summary.last_new, summary.waiting), (1, 1));
    app.online.confirm.result = None;
    let text = words(&frame(&mut app));
    assert!(text.contains("Confirmations without a QSO: 1"), "{text}");
    app.show_waiting_confirmations(ConfirmService::Lotw);
    assert!(words(&frame(&mut app)).contains("there is no such QSO"));

    let later = add(&app, "K2BB", "1205");
    pump(&mut app, "rechecked", |app| {
        app.online
            .confirm
            .summary_for(ConfirmService::Lotw)
            .is_some_and(|summary| summary.waiting == 0)
    });
    assert_eq!(read(&app, later).lotw_qsl_rcvd, "Y");
    let open = app.online.confirm.result.as_ref().unwrap();
    assert!(open.pending.is_empty(), "the open list follows");
    // Ponowne dopasowanie nie napędza samo siebie.
    for _ in 0..20 {
        app.drain_log_deltas();
        app.poll_online_sync_logs();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.online.confirm.recheck, Recheck::Nothing);
    assert!(!app.online.confirm.recheck_busy.load(Ordering::SeqCst));
}

/// Pobór przy starcie jest wyłączony, dopóki operator go nie włączy.
#[tokio::test(flavor = "multi_thread")]
async fn v160_4b_the_start_download_is_off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    for login in [
        &mut app.config.lotw_username,
        &mut app.config.lotw_password,
        &mut app.config.eqsl_username,
        &mut app.config.eqsl_password,
    ] {
        *login = "TEST_ONLY".into();
    }
    app.start_confirmations(dir.path());
    let busy = |app: &SpLogApp, service| app.online.fetch_busy(service).load(Ordering::SeqCst);
    assert!(!busy(&app, ConfirmService::Lotw) && !busy(&app, ConfirmService::Eqsl));
    app.config.eqsl_fetch_daily = true;
    app.start_confirmations(dir.path());
    assert!(!busy(&app, ConfirmService::Lotw));
    let failed = |app: &SpLogApp| app.online.online_sync_logs.len();
    pump(&mut app, "the closed port", |app| failed(app) > 0);
    let before = failed(&app);
    app.start_confirmations(dir.path());
    pump(&mut app, "nothing", |_| true);
    assert_eq!(failed(&app), before, "once a day, also after a failure");
}

/// Okno porównania: cztery grupy, wysyłka i import dopiero z przycisku, import do cofnięcia.
#[tokio::test(flavor = "multi_thread")]
async fn v160_4b_the_qrz_comparison_acts_only_on_a_click() {
    use crate::cloud::upload_plan::UploadTarget;
    use crate::core::log_compare::{Comparer, LocalQso};
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let here = add(&app, "K1AA", "1200");
    let mut comparer = Comparer::new(
        vec![LocalQso {
            id: here,
            callsign: "K1AA".into(),
            band: "20m".into(),
            mode: "CW".into(),
            at: Some(1_796_126_400),
        }],
        std::collections::HashSet::default(),
    );
    let mut there = QsoRecord::new("K7GG", "20m", "CW");
    there.qso_date = "20261202".into();
    there.time_on = "1500".into();
    there.qrzcom_upload_status = Some("Y".into());
    comparer.push(there);
    let journal = app.active_journal.id.clone();
    app.finish_qrz_compare(journal, Ok(comparer.finish()));
    let text = words(&frame(&mut app));
    for expected in [
        "The same: 0. Only here: 1. Only there: 1. Different: 0.",
        "K1AA  20261201 1200, 20m, CW",
        "K7GG  20261202 1500, 20m, CW",
        "Add to the upload queue (1)",
        "Import into the log (1)",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    let calls = |app: &SpLogApp| {
        let id = app.active_journal.id.clone();
        let all = app
            .services
            .db
            .read_blocking(move |db| db.get_all_qsos_for_journal(&id));
        all.unwrap().len()
    };
    assert_eq!(calls(&app), 1);
    app.import_missing();
    pump(&mut app, "import", |app| calls(app) == 2);
    app.send_missing_to_qrz();
    pump(&mut app, "queue", |app| {
        app.services.uploads.view().of(UploadTarget::Qrz).waiting == 1
    });
    let text = words(&frame(&mut app));
    assert!(!text.contains("Import into the log"), "{text}");
    app.stop_adif_import();
}
