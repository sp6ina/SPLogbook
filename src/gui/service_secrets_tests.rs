// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Tajemnice wszystkich serwisów naraz (`v1.6.0` #4, `4B`): w każdym polu jest znane sztuczne
//! hasło, a atrapa odsyła w odpowiedzi całe żądanie, więc każde hasło wraca do programu. Potem
//! test szuka go wszędzie, gdzie program coś pokazuje albo zapisuje.

use crate::cloud::confirm_fetch::FetchEndpoints;
use crate::cloud::upload_worker::{Endpoints, UploadCredentials, UploadHub};
use crate::core::confirm_sync::ConfirmService;
use crate::core::credentials::tests::FakeStore;
use crate::core::database::upload_queue::Enqueue;
use crate::core::i18n::Language;
use crate::core::upload_plan::UploadTarget;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::SpLogApp;
use crate::gui::app::tests::seeded_file_app;
use crate::gui::state::SyncTab;
use eframe::egui;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Znak rozpoznawczy każdego hasła; znaki po nim zmieniają się przy kodowaniu adresu i HTML.
const MARK: &str = "TESTSECRET";

/// Zakładki z danymi serwisów, kolejką i dziennikiem zdarzeń.
const TABS: [SyncTab; 8] = [
    SyncTab::Services,
    SyncTab::Lotw,
    SyncTab::Eqsl,
    SyncTab::Clublog,
    SyncTab::QrzHamqth,
    SyncTab::CloudlogHrdlog,
    SyncTab::Queue,
    SyncTab::Logs,
];

fn secret(name: &str) -> String {
    format!("{MARK}{name}+/=&%<x>")
}

/// Log całego procesu; inne testy też do niego piszą, ale nie znają tych haseł.
struct Memory(Mutex<String>);

impl log::Log for Memory {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        let text = record.args().to_string();
        if text.contains(MARK) {
            let mut lines = self.0.lock().unwrap();
            let _ = writeln!(lines, "{}: {text}", record.target());
        }
    }
    fn flush(&self) {}
}

fn log_lines() -> &'static Memory {
    static LOG: OnceLock<&'static Memory> = OnceLock::new();
    LOG.get_or_init(|| {
        let memory: &'static Memory = Box::leak(Box::new(Memory(Mutex::default())));
        log::set_logger(memory).expect("tylko ten test ustawia log");
        log::set_max_level(log::LevelFilter::Trace);
        memory
    })
}

fn request(stream: &mut std::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            });
            if body.len() >= length.unwrap_or(0) {
                return text;
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return text,
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
    }
}

/// Serwis, który odpowiada kodem `status` i treścią otrzymanego żądania.
fn echo(status: u16) -> (String, Arc<Mutex<String>>, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (seen, count) = (Arc::new(Mutex::new(String::new())), Arc::default());
    let (all, requests): (_, Arc<AtomicUsize>) = (Arc::clone(&seen), Arc::clone(&count));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let text = request(&mut stream);
            all.lock().unwrap().push_str(&text);
            // Same hasła na początku, żeby zmieściły się w krótkim opisie błędu.
            let start = text.find(MARK).map_or(0, |at| at.saturating_sub(30));
            let start = (0..=start).rev().find(|at| text.is_char_boundary(*at));
            let body = format!("{}\n{text}", &text[start.unwrap_or(0)..]);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            requests.fetch_add(1, Ordering::SeqCst);
        }
    });
    (base, seen, count)
}

fn app(dir: &Path, base: &str, token: bool) -> SpLogApp {
    let mut app = seeded_file_app(dir, &[("DEFAULT", 2)]);
    app.gui.appearance.language = Language::En;
    app.active_journal.station_callsign = "SP6INA".into();
    let config = &mut app.config;
    config.station.callsign = "SP6INA".into();
    config.lotw_username = "SP6INA".into();
    config.lotw_password = secret("LOTW");
    config.eqsl_username = "SP6INA".into();
    config.eqsl_password = secret("EQSL");
    config.qrz_username = "SP6INA".into();
    config.qrz_password = secret("QRZXML");
    config.qrz_api_key = secret("QRZKEY");
    config.clublog_callsign = "SP6INA".into();
    config.clublog_email = "test@example.invalid".into();
    config.clublog_password = secret("CLUBPASS");
    config.clublog_api_key = secret("CLUBKEY");
    if token {
        config.clublog_token = format!("cl_{}", secret("CLUBTOKEN"));
        config.clublog_account_callsign = "SP6INA".into();
    }
    config.hamqth_username = "SP6INA".into();
    config.hamqth_password = secret("HAMQTH");
    config.hrdlog_username = "SP6INA".into();
    config.hrdlog_upload_code = secret("HRDLOG");
    config.cloudlog_url = base.into();
    config.cloudlog_api_key = secret("WAVELOG");
    config.cloudlog_station_id = "1".into();
    config.rest_api_key = secret("REST");
    config.lan_sync_secret = secret("LAN");
    app.start_confirmations(dir);
    app.online.confirm.endpoints = FetchEndpoints::fake(base);
    let (uploads, events) = UploadHub::with_endpoints(
        app.services.db.clone(),
        UploadCredentials::from_config(&app.config),
        Endpoints::fake(base),
    );
    app.services.uploads = uploads;
    app.online.upload_events = Some(events);
    app.online.show_online_sync_window = true;
    app
}

/// Napisy wszystkich zakładek okna i okien wyników.
fn windows(app: &mut SpLogApp) -> String {
    let mut words = Vec::new();
    for tab in TABS {
        app.online.active_tab = tab;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = egui::vec2(1600.0, 4000.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.unwrap();
        let tree = A11yTree::from_update(&update);
        words.extend(tree.label_texts());
        words.extend(tree.names_with_role(egui::accesskit::Role::Button));
        words.push(format!("{update:?}"));
    }
    words.join("\n")
}

/// Surowa treść każdego pliku w katalogu dziennika i ustawień.
fn files(dir: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            found.push((path.display().to_string(), text));
        }
    }
    found
}

fn clean(place: &str, text: &str) {
    if let Some(at) = text.find(MARK) {
        let near: String = text[at..].chars().take(60).collect();
        panic!("{place}: {near}");
    }
}

async fn every_place_is_clean(status: u16, token: bool) {
    let log = log_lines();
    let dir = tempfile::tempdir().unwrap();
    let (base, seen, count) = echo(status);
    let mut app = app(dir.path(), &base, token);

    let ids = app.services.db.write_blocking(|db| {
        let ids: Vec<i64> = db
            .get_all_qsos_for_journal("DEFAULT")?
            .iter()
            .filter_map(|q| q.id)
            .collect();
        for target in UploadTarget::ALL {
            // TQSL jest osobnym programem i nie dostaje żadnego hasła.
            if target != UploadTarget::Lotw {
                db.enqueue_upload(ids[0], target, Enqueue::Now)?;
            }
        }
        Ok(ids)
    });
    let id = ids.unwrap()[0];
    app.services.uploads.start();
    for service in ConfirmService::ALL {
        app.start_confirm_fetch(service, true);
    }
    app.check_wavelog();
    if token {
        app.test_clublog();
    }

    // Sześć wysyłek, cztery albo pięć poborów i sprawdzenia połączeń.
    let start = Instant::now();
    let mut quiet_since = Instant::now();
    let mut before = 0;
    while quiet_since.elapsed() < Duration::from_millis(1500) || before < 10 {
        app.poll_online_sync_logs();
        app.poll_upload_events();
        app.drain_log_deltas();
        let now = count.load(Ordering::SeqCst);
        if now != before {
            before = now;
            quiet_since = Instant::now();
        }
        assert!(start.elapsed() < Duration::from_secs(60), "requests: {now}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Atrapa naprawdę dostała hasła, więc cisza niżej coś znaczy.
    let received = seen.lock().unwrap().clone();
    for name in ["LOTW", "EQSL", "QRZKEY", "HAMQTH", "HRDLOG", "WAVELOG"] {
        assert!(received.contains(&format!("{MARK}{name}")), "{name}");
    }
    let club = if token { "CLUBTOKEN" } else { "CLUBPASS" };
    assert!(received.contains(&format!("{MARK}{club}")));

    clean("windows", &windows(&mut app));
    let lines = app.online.online_sync_logs.clone();
    assert!(lines.len() > 5, "{lines:?}");
    clean("log of the window", &lines.join("\n"));
    clean("Debug of the settings", &format!("{:?}", app.config));
    let credentials = UploadCredentials::from_config(&app.config);
    clean("Debug of the login details", &format!("{credentials:?}"));
    clean(
        "Debug of the Club Log access",
        &format!("{:?}", app.clublog_access()),
    );
    clean(
        "Debug of the server",
        &format!("{:?}", app.wavelog_server()),
    );

    let filter = crate::core::database::history::HistoryFilter {
        qso_id: Some(id),
        ..Default::default()
    };
    let history = app
        .services
        .db
        .read_blocking(move |db| db.history_page(&filter, i64::MAX, 100));
    clean("history", &format!("{:?}", history.unwrap()));
    let store = FakeStore::default();
    app.config
        .save_with_store(&dir.path().join("station_config.json"), &store)
        .unwrap();
    let files = files(dir.path());
    assert!(files.len() >= 2, "{}", files.len());
    for (name, text) in &files {
        clean(name, text);
    }

    // Raport awarii: panika z opisem ostatniego błędu serwisu.
    let details = crate::core::crash_report::PanicDetails {
        thread: "main".into(),
        message: lines.join("; "),
        location: None,
        backtrace: String::new(),
        anchor_address: 0,
    };
    let report = crate::core::crash_report::panic_report(
        crate::core::build_info::BuildIdentity::current(),
        &details,
        "2026-12-25T12:00:00Z",
        &crate::core::crash_report::Redactor::new(Vec::new(), None),
    );
    clean("crash report", &report);
    clean("log", &log.0.lock().unwrap());
}

/// 200, 400, 401 i 500 idą innymi drogami: treść nieznana, odrzucenie, wstrzymanie, wynik
/// nieznany.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_no_password_leaves_the_requests() {
    for (status, token) in [(200, false), (400, true), (401, false), (500, true)] {
        Box::pin(every_place_is_clean(status, token)).await;
    }
}
