// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy statusów zawodów na spotach (`v1.6.0` `1C.3`).

use super::spot_status::status_app;
use super::*;

/// Program z dziennikiem testowym i trwającą sesją zawodów `name`; okno zawodów jest zamknięte.
fn contest_app(dir: &std::path::Path, name: &str) -> Box<SpLogApp> {
    let mut app = status_app(dir);
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.cq_zone = 15;
    app.contest.name = name.to_string();
    app.start_contest_session();
    assert!(app.settle_needed(SETTLE));
    app
}

const CQ_WW: &str = "CQ World Wide DX Contest (CW)";

/// Zapisuje QSO formularzem, tak jak operator.
fn work(app: &mut SpLogApp, call: &str, band: &str, mode: &str) {
    app.entry.callsign = call.to_string();
    app.entry.band = band.to_string();
    app.entry.mode = mode.to_string();
    app.save_qso();
    assert!(app.settle_needed(SETTLE));
}

/// Liczba QSO sesji w migawce; `None` — statusów zawodów nie ma.
fn session_qsos(app: &SpLogApp) -> Option<usize> {
    app.cluster.contest.current().map(|snapshot| snapshot.len())
}

/// Sesja jest liczona bez okna zawodów; po jej końcu i w innym dzienniku statusów nie ma.
#[test]
fn v160_1c3_the_session_is_followed_with_the_contest_window_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), CQ_WW);
    assert_eq!(session_qsos(&app), Some(0), "older QSOs do not count");
    work(&mut app, "DL1ABC", "20m", "CW");
    work(&mut app, "K1ABC", "40m", "CW");
    assert_eq!(session_qsos(&app), Some(2));
    assert_eq!(
        app.cluster.contest.loads(),
        1,
        "saving needs no second read"
    );

    app.end_contest_session();
    app.poll_log_pipeline();
    assert_eq!(session_qsos(&app), None, "the session has ended");
    app.resume_contest_session();
    assert!(app.settle_needed(SETTLE));
    assert_eq!(session_qsos(&app), Some(2));

    if let Some(session) = app.contest.session.as_mut() {
        session.journal_id = "OTHER".to_string();
    }
    app.poll_log_pipeline();
    assert_eq!(session_qsos(&app), None, "a session of another journal");
}
