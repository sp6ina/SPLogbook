// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cloud::confirm_fetch::FetchEndpoints;
use crate::core::upload_state::{QRZ_CONFIRMED, sent_field};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::tests::seeded_file_app;
use std::time::{Duration, Instant};

fn app(dir: &std::path::Path) -> SpLogApp {
    let mut app = seeded_file_app(dir, &[("DEFAULT", 0)]);
    app.gui.appearance.language = Language::En;
    app.active_journal.station_callsign = "SP6INA".into();
    app.start_confirmations(dir);
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::Services;
    app
}

fn add(app: &SpLogApp, call: &str, dxcc: u32, change: impl FnOnce(&mut QsoRecord)) -> i64 {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261201".into();
    qso.time_on = "1200".into();
    qso.dxcc = Some(dxcc);
    qso.journal_id = Some(app.active_journal.id.clone());
    change(&mut qso);
    let added = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    added.unwrap()
}

fn frame(app: &mut SpLogApp) -> A11yTree {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 1400.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

fn pump(app: &mut SpLogApp, what: &str, ready: impl Fn(&SpLogApp) -> bool) {
    let start = Instant::now();
    loop {
        app.poll_log_pipeline();
        app.poll_online_sync_logs();
        if ready(app) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Atrapa LoTW i QRZ: `true`, gdy żądanie jest o LoTW.
fn fake(answer: impl Fn(bool) -> String + Send + 'static) -> (String, Arc<AtomicBool>) {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let qrz = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&qrz);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = [0_u8; 4096];
            let read = stream.read(&mut head).unwrap_or(0);
            let lotw = head[..read].starts_with(b"GET");
            seen.fetch_or(!lotw, Ordering::SeqCst);
            let body = answer(lotw);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, qrz)
}

const EMPTY_LOTW: &str = "ARRL Logbook of the World Status Report\n\
    <APP_LoTW_NUMREC:1>0\n<eoh>\n<APP_LoTW_EOF>\n";

fn with_logins(app: &mut SpLogApp, base: &str) {
    app.online.confirm.endpoints = FetchEndpoints::fake(base);
    app.config.lotw_username = "sp6ina".into();
    app.config.lotw_password = "FAKE-LOTW".into();
    app.config.qrz_api_key = "FAKE-QRZ".into();
}

/// Tabela mówi o każdym serwisie, a „pobierz ze wszystkich” idzie po kolei i pomija serwisy
/// bez danych logowania.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_all_services_are_fetched_one_after_another() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let tree = frame(&mut app);
    let words = tree.label_texts().join("\n");
    for expected in [
        "no login details",
        "upload only",
        "L LoTW",
        "Needs a decision",
    ] {
        assert!(words.contains(expected), "{expected}\n{words}");
    }
    // Czytnik ekranu słyszy serwis i kolumnę, a nie samą liczbę.
    assert!(tree.has_label("Club Log, To send: 0"));
    app.fetch_all_services();
    assert_eq!(app.online.services.current, None, "nothing to fetch from");

    let (base, qrz) = fake(|lotw| {
        if lotw {
            EMPTY_LOTW.into()
        } else {
            "RESULT=OK&COUNT=0&ADIF=".into()
        }
    });
    with_logins(&mut app, &base);
    app.fetch_all_services();
    assert_eq!(app.online.services.current, Some(ConfirmService::Lotw));
    assert_eq!(app.online.services.queue, [ConfirmService::Qrz]);
    pump(&mut app, "both", |app| {
        app.online.services.current.is_none() && app.online.services.queue.is_empty()
    });
    assert!(qrz.load(Ordering::SeqCst));
    assert!(
        app.online
            .confirm
            .summary_for(ConfirmService::Lotw)
            .is_some()
    );
}

/// „Przerwij” kończy bieżący pobór i nie zaczyna następnego.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_stopping_the_round_starts_no_other_service() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (base, qrz) = fake(move |_| {
        let _ = wait.recv_timeout(Duration::from_secs(20));
        EMPTY_LOTW.into()
    });
    with_logins(&mut app, &base);
    app.fetch_all_services();
    let tree = frame(&mut app);
    assert!(tree.label_texts().join("\n").contains("LoTW: "));
    app.stop_fetch_all();
    release.send(()).unwrap();
    pump(&mut app, "stopped", |app| {
        app.online.services.current.is_none()
    });
    assert!(app.online.services.queue.is_empty());
    assert!(!qrz.load(Ordering::SeqCst), "QRZ was not asked");
    let summary = app.online.confirm.summary_for(ConfirmService::Lotw);
    assert!(summary.is_none(), "a stopped download is not a success");
}

/// Lista braków podaje drogę i wybiera stację, która wysyła do LoTW.
#[test]
fn v160_4b_the_gap_list_names_the_way_to_confirm() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    add(&app, "K0OK", 291, |qso| qso.lotw_qsl_rcvd = "Y".into());
    add(&app, "K1AA", 291, |qso| {
        qso.band = "40m".into();
        qso.qsl_manager = Some("w3hnk".into());
    });
    add(&app, "JA1LOTW", 339, |qso| qso.time_on = "1100".into());
    let newest = add(&app, "JA2BB", 339, |qso| {
        qso.extra_fields.push((CLUBLOG_MATCH.into(), "Y".into()));
    });
    let list = dir.path().join("lotw.csv");
    std::fs::write(&list, "JA1LOTW,2026-12-01,10:00:00\n").unwrap();
    app.cluster.alerts.lotw.poll(&list, || {});
    pump(&mut app, "index", |app| app.journal_len() == 4);
    let start = Instant::now();
    while app.cluster.alerts.lotw.users().is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        app.cluster.alerts.lotw.poll(&list, || {});
        std::thread::sleep(Duration::from_millis(5));
    }
    app.find_confirm_gaps();
    pump(&mut app, "gaps", |app| app.online.services.gaps.is_some());
    let rows = &app.online.services.gaps.as_ref().unwrap().rows;
    let short: Vec<_> = rows
        .iter()
        .map(|row| (row.gap.kind, row.qso.callsign.as_str()))
        .collect();
    assert_eq!(
        short,
        [(GapKind::Country, "JA1LOTW"), (GapKind::Band, "K1AA")]
    );
    let tree = frame(&mut app);
    let mut text = tree.label_texts().join("\n");
    text.push_str(
        &tree
            .names_with_role(egui::accesskit::Role::Button)
            .join("\n"),
    );
    for expected in [
        "New countries (1)",
        "the station uploads to LoTW, last on 2026-12-01",
        "(similar QSOs: 1)",
        "card via the manager W3HNK",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    // Bez listy LoTW zostaje stacja z trafieniem w Club Log.
    app.cluster.alerts.lotw = crate::gui::state::spot_alerts::CallListState::default();
    app.online.services.gaps = None;
    app.find_confirm_gaps();
    pump(&mut app, "gaps again", |app| {
        app.online.services.gaps.is_some()
    });
    let first = &app.online.services.gaps.as_ref().unwrap().rows[0];
    assert_eq!(first.qso.id, Some(newest));
    assert!(first.routes.other_log && first.routes.lotw.is_none());
}

/// Kolumna „QSL” widzi pola dodatkowe, a po zmianie wysłanego QSO pokazuje znak zmiany.
#[test]
fn v160_4b_the_log_row_shows_extra_fields_and_later_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let id = add(&app, "K1AA", 291, |qso| {
        qso.lotw_qsl_sent = "Y".into();
        qso.clublog_upload_status = Some("Y".into());
        for (field, value) in [
            (QRZ_CONFIRMED, "Y"),
            (sent_field(UploadTarget::HrdLog).status_extra, "Y"),
        ] {
            qso.extra_fields.push((field.into(), value.into()));
        }
    });
    pump(&mut app, "index", |app| app.journal_len() == 1);
    let shown = |app: &mut SpLogApp| {
        let row = app.log_rows_by_id(&[id]).remove(&id).unwrap();
        crate::core::service_state::compact(&service_states(&row))
    };
    assert_eq!(shown(&mut app), "L⬆ C⬆ Z✔ R⬆");
    app.log.pages.clear();
    assert_eq!(
        shown(&mut app),
        "L⬆ C⬆ Z✔ R⬆",
        "read back from the database"
    );
    let mut edited = app
        .log_rows_by_id(&[id])
        .remove(&id)
        .unwrap()
        .as_ref()
        .clone();
    edited.time_on = "1210".into();
    let written = app
        .services
        .db
        .write_blocking(move |db| db.update_qso(id, &edited));
    written.unwrap();
    pump(&mut app, "change", |app| {
        !app.log.pages.is_empty() || app.journal_len() == 1
    });
    assert_eq!(shown(&mut app), "L⬆! C⬆! Z✔ R⬆!");
    let row = app.log_rows_by_id(&[id]).remove(&id).unwrap();
    let words = service_lines(&row, Language::En).join("\n");
    for expected in ["LoTW: changed after sending", ": confirmed (does not count"] {
        assert!(words.contains(expected), "{expected}\n{words}");
    }
}

/// Znaki stanu są w czcionkach wbudowanych w program.
#[test]
fn v160_4b_state_signs_are_in_the_built_in_fonts() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let drawn = |text: &str| {
            let font = egui::FontId::proportional(13.0);
            let color = ui.palette().text_muted;
            let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, color));
            galley.rows[0].glyphs[0].uv_rect
        };
        let missing = drawn("\u{E123}");
        for text in ["✔", "≈", "⬆", "⚠", "📥"] {
            assert_ne!(drawn(text), missing, "{text}");
        }
    });
    output.textures_delta.clear();
}

/// Przycisk w zestawieniu serwisów otwiera wskazaną zakładkę, a nie wraca od razu do starej.
#[test]
fn v160_7b_a_button_in_a_tab_can_open_another_tab() {
    use eframe::egui;
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |app: &mut SpLogApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 1400.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
        });
        output.textures_delta.clear();
        A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
    };
    draw(&mut app, Vec::new());
    let tree = draw(&mut app, Vec::new());
    for event in tree.click_events(UploadTarget::HamQth.label()) {
        draw(&mut app, vec![event]);
    }
    assert_eq!(app.online.active_tab, SyncTab::QrzHamqth);
}
