// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cloud::clublog::tests::FakeApi;
use crate::cloud::wavelog::tests::{NOTHING, log_page, record};
use crate::core::upload_state::upload_status;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::tests::seeded_file_app;
use crate::gui::state::SyncTab;
use std::time::{Duration, Instant};

const KEY: &str = "wl_TEST_SECRET_DO_NOT_USE";

fn app(dir: &std::path::Path, address: &str) -> SpLogApp {
    let mut app = seeded_file_app(dir, &[("DEFAULT", 0)]);
    app.gui.appearance.language = Language::En;
    app.active_journal.station_callsign = "SP6INA".into();
    app.start_confirmations(dir);
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::CloudlogHrdlog;
    app.config.cloudlog_url = address.trim_end_matches("/api/v1").into();
    app.config.cloudlog_api_key = KEY.into();
    app.config.cloudlog_station_id = "1".into();
    app
}

fn frame(app: &mut SpLogApp) -> String {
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
    let tree = A11yTree::from_update(&output.platform_output.accesskit_update.unwrap());
    let mut words = tree.label_texts();
    words.extend(tree.names_with_role(egui::accesskit::Role::Button));
    words.join("\n")
}

fn pump(app: &mut SpLogApp, what: &str, ready: impl Fn(&SpLogApp) -> bool) {
    let start = Instant::now();
    loop {
        app.drain_log_deltas();
        app.poll_online_sync_logs();
        app.poll_adif_import();
        if ready(app) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn marked(app: &SpLogApp) -> Option<String> {
    let store = app.online.confirm.store.clone().unwrap();
    let states = store.of_journal(&app.active_journal.id);
    let of_new = states
        .into_iter()
        .find(|state| state.key.query == crate::core::confirm_sync::NEW_QSOS)?;
    of_new.marker
}

/// Profil wybiera się z listy, a inny znak profilu jest widoczny przed wysyłką.
#[test]
fn v160_4b_the_profile_list_warns_about_another_callsign() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path(), "https://log.example.com/api/v1");
    let text = frame(&mut app);
    assert!(text.contains("Click “Check the connection”"), "{text}");
    assert!(!text.contains("Download new QSOs"));
    assert!(!text.contains("SECRET"));
    let station = |id: &str, callsign: &str| Station {
        id: id.into(),
        name: "Home".into(),
        callsign: callsign.into(),
        grid: "JO80".into(),
        active: true,
    };
    app.finish_wavelog_check(Ok(ServerInfo {
        base: "https://log.example.com/index.php/api".into(),
        wavelog: Some("2.1".into()),
        can_write: Some(false),
        stations: vec![station("1", "SP6INA/P"), station("2", "SP6INA")],
    }));
    assert_eq!(app.config.cloudlog_url, "https://log.example.com");
    let text = frame(&mut app);
    for expected in [
        "Wavelog 2.1",
        "This key is read-only",
        "has the callsign SP6INA/P, and this log has SP6INA",
        "Download new QSOs",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    // Cloudlog: bez pobierania i po jednym QSO.
    app.finish_wavelog_check(Ok(ServerInfo {
        base: "https://log.example.com/index.php/api".into(),
        wavelog: None,
        can_write: None,
        stations: vec![station("1", "SP6INA")],
    }));
    let text = frame(&mut app);
    assert!(text.contains("Wavelog or Cloudlog"), "{text}");
    assert!(!text.contains("Download new QSOs") && !text.contains("has the callsign"));
}

/// Nowe QSO wchodzą dopiero po zgodzie, nie wracają na serwer, a znacznik czeka na import.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_new_wavelog_qsos_are_imported_once_and_never_sent_back() {
    let fake = FakeApi::start(|line| {
        assert!(line.contains("/get_contacts_adif"), "{line}");
        let records = [record("K1AA", "1200", ""), record("K2BB", "1300", "")];
        (200, "", log_page(&records, 7))
    });
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path(), &fake.base);
    // Wysłane stąd wcześniej, zapisane na serwerze 5 minut później: to samo QSO.
    let mut own = crate::core::qso::QsoRecord::new("K1AA", "20m", "CW");
    own.qso_date = "20261225".into();
    own.time_on = "1155".into();
    own.journal_id = Some(app.active_journal.id.clone());
    let added = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&own));
    added.unwrap();
    app.fetch_wavelog_qsos();
    pump(&mut app, "preview", |app| {
        app.online.confirm.comparison.is_some()
    });
    let text = frame(&mut app);
    assert!(text.contains("K2BB") || text.contains("(1)"), "{text}");
    assert_eq!(marked(&app), None, "nothing is imported yet");
    let result = app.online.confirm.comparison.as_ref().unwrap();
    assert_eq!(result.comparison.only_there.len(), 1);
    app.import_missing();
    pump(&mut app, "marker", |app| marked(app).is_some());
    assert_eq!(marked(&app).as_deref(), Some("7"));
    let journal = app.active_journal.id.clone();
    let qsos = app
        .services
        .db
        .read_blocking(move |db| {
            let ids: Vec<i64> = db
                .get_all_qsos_for_journal(&journal)?
                .iter()
                .filter_map(|qso| qso.id)
                .collect();
            db.qsos_with_extras_by_ids(&journal, &ids)
        })
        .unwrap();
    assert_eq!(qsos.len(), 2);
    let new = qsos.iter().find(|qso| qso.callsign == "K2BB").unwrap();
    assert_eq!(upload_status(new, UploadTarget::Cloudlog), Some("Y"));
    let summary = app.online.confirm.summary_for(ConfirmService::Wavelog);
    assert!(summary.is_none(), "it is not a confirmation download");

    // Następny odczyt zaczyna od numeru 7 i nie ma nic nowego.
    let later = FakeApi::start(|_| (200, "", NOTHING.into()));
    let server = app.config.cloudlog_url.clone();
    assert_ne!(server, "");
    drop(fake);
    app.config.cloudlog_url = later.base.trim_end_matches("/api/v1").into();
    app.fetch_wavelog_qsos();
    let busy = Arc::clone(&app.online.wavelog.busy);
    pump(&mut app, "second", |_| !busy.load(Ordering::SeqCst));
    // Inny adres to inny serwer, więc numer z poprzedniego nie obowiązuje.
    assert!(later.requests()[0].contains(r#""fetchfromid":0"#));
}
