// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Emisja, „zrobione” i zgłaszający spotu (`v1.6.0` #1, `1D.1`): QSO zapisane pod inną nazwą
//! emisji, jawna emisja z najświeższego zgłoszenia oraz człowiek i automat.

use super::contest_spots::shown;
use super::spot_alerts::{heard, node, send, wsjtx_app};
use super::spot_status::status_app;
use super::*;
use crate::cluster::aggregator::SpotSource;
use crate::cluster::award_spots::{AwardProgram, parse_pota_spots};
use crate::cluster::spot_info::SpotCategory;
use crate::cluster::telnet::{DxSpot, parse_dx_spot};
use crate::core::spot_alert::Condition;
use crate::gui::state::SpotBadgeKind;

/// Emisja i `SUBMODE` w dzienniku, a potem spot (kHz, komentarz) tej samej emisji.
const SAME_MODE: [(&str, Option<&str>, f64, &str); 17] = [
    ("USB", None, 14_250.0, "SSB"),
    ("LSB", None, 7_150.0, "SSB"),
    ("SSB", Some("USB"), 14_250.0, "SSB"),
    ("CW-R", None, 14_020.0, "CW"),
    ("CW-U", None, 14_020.0, "CW"),
    ("CW-L", None, 14_020.0, "CW"),
    ("PSK", Some("PSK31"), 14_071.0, "PSK31"),
    ("PSK31", None, 14_071.0, "BPSK"),
    ("PSK", Some("PSK125"), 14_071.0, "PSK125"),
    ("MFSK", Some("JS8"), 14_078.0, "JS8"),
    ("JS8", None, 14_078.0, "JS8"),
    ("MFSK", Some("FT4"), 14_080.0, "FT4"),
    ("FT8", None, 14_074.0, "FT8"),
    ("RTTY-R", None, 14_085.0, "RTTY"),
    ("RTTY", Some("ASCI"), 14_085.0, "RTT"),
    ("CWN", None, 14_020.0, "CW"),
    ("RTTYR", None, 14_085.0, "RTTY"),
];

fn stored(call: &str, khz: f64, mode: &str, submode: Option<&str>) -> QsoRecord {
    let band = crate::core::bandplan::freq_khz_to_band(khz).unwrap();
    let mut q = QsoRecord::new(call, band, mode);
    q.submode = submode.map(str::to_string);
    q.qso_date = "20260102".to_string();
    q.time_on = "120000".to_string();
    q.dxcc = Some(230);
    q.journal_id = Some("DEFAULT".to_string());
    q
}

/// `A-MED-02`: QSO z radia i z importu ADIF mają inną nazwę emisji niż spot, a to ta sama stacja:
/// po zapisaniu QSO, po pełnym wczytaniu i w dekodach WSJT-X.
#[tokio::test]
async fn v160_1d1_a_med_02_a_station_is_worked_under_every_name_of_its_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let call = |n: usize| format!("DL8{}", char::from(b'A' + n as u8));
    let mut failed = Vec::new();
    for loaded in [false, true] {
        for (n, (mode, submode, khz, comment)) in SAME_MODE.into_iter().enumerate() {
            let context = format!("{mode} {submode:?} -> {comment}, loaded {loaded}");
            let spot = s9_spot(&call(n), khz, comment);
            if !loaded {
                assert_ne!(app.cluster_spot_badge(&spot), SpotBadgeKind::Worked);
                let q = stored(&call(n), khz, mode, submode);
                app.services
                    .db
                    .write_blocking(move |db| db.insert_qso(&q))
                    .unwrap();
                app.poll_log_pipeline();
            }
            if app.cluster_spot_badge(&spot) != SpotBadgeKind::Worked {
                failed.push(context.clone());
            }
            if matches!(comment, "FT8" | "FT4" | "JS8")
                && app.wsjtx_mark(&call(n), &spot.band, comment) != WsjtxMark::WorkedBefore
            {
                failed.push(format!("WSJT-X: {context}"));
            }
        }
        app.cluster.needed.request_reload();
        assert!(app.settle_needed(SETTLE));
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // Różne emisje cyfrowe zostają różne.
    let other = |n: usize, khz: f64, comment: &str| s9_spot(&call(n), khz, comment);
    for (n, khz, comment) in [
        (9, 14_074.0, "FT8"),
        (9, 14_080.0, "FT4"),
        (11, 14_074.0, "FT8"),
        (12, 14_080.0, "FT4"),
        (12, 14_078.0, "JS8"),
        (6, 14_085.0, "RTTY"),
        (6, 14_071.0, "PSK63"),
        (13, 14_071.0, "PSK31"),
    ] {
        let badge = app.cluster_spot_badge(&other(n, khz, comment));
        assert_ne!(badge, SpotBadgeKind::Worked, "{n} {comment}");
    }
}

/// `A-MED-02`: ostrzeżenie o duplikacie i lista poprzednich łączności w formularzu porównują tę
/// samą emisję, a nie tekst.
#[test]
fn v160_1d1_a_med_02_the_entry_form_knows_the_same_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    let view: V150View = |app, ui| crate::gui::qso_entry::render_qso_entry_body(app, ui);
    let mut failed = Vec::new();
    for (mode, submode, entry_mode, dupe) in [
        ("SSB", Some("USB"), "USB", true),
        ("USB", None, "SSB", true),
        ("CW", None, "CW-R", true),
        ("PSK", Some("PSK31"), "PSK31", true),
        ("MFSK", Some("JS8"), "JS8", true),
        ("CW", None, "cw", true),
        ("MFSK", Some("JS8"), "FT8", false),
        ("PSK", Some("PSK31"), "RTTY", false),
    ] {
        let q = stored("DL8AA", 14_020.0, mode, submode);
        app.entry.callsign = "DL8AA".to_string();
        app.entry.band = "20m".to_string();
        app.entry.mode = entry_mode.to_string();
        app.entry.past_qsos_for_active_call = vec![q];
        let marks = |app: &mut SpLogApp, text: &str| shown(&ctx, app, view, text);
        let seen = (marks(&mut app, "⚠ DUPE!") > 0, marks(&mut app, "DUPE!") > 0);
        if seen != (dupe, dupe) {
            failed.push(format!("{mode} {submode:?} / {entry_mode}: {seen:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn first_mode(app: &SpLogApp) -> String {
    let mode = app.spot_mode(&app.cluster.spots[0]);
    mode.map_or_else(String::new, |mode| mode.log_mode().to_string())
}

/// `A-MED-01`: FT4 i JS8 zostają sobą na każdej drodze, a słowo emisji wygrywa ze znacznikiem FT8.
#[tokio::test]
async fn v160_1d1_a_med_01_an_explicit_mode_wins_on_every_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let _rx = wsjtx_app(&mut app);
    app.config.cluster_spots.wsjtx_cq_spots = true;
    let node = node(&mut app);
    let time = jiff::Timestamp::now().strftime("%H%M").to_string();
    let mut failed = Vec::new();
    let mut check = |app: &mut SpLogApp, path: &str, mode: &str, is_ft8: bool| {
        let seen = (first_mode(app), app.cluster.spots[0].is_ft8);
        if seen != (mode.to_string(), is_ft8) {
            failed.push(format!("{path}: {seen:?}, expected {mode} {is_ft8}"));
        }
        app.cluster.spots.clear();
    };
    for mode in ["FT8", "FT4", "JS8"] {
        let line = format!("DX de SP9XYZ: 14080.0 JA1XX {mode} -10 dB {time}Z");
        send(&mut app, &node, &[parse_dx_spot(&line).unwrap()]);
        check(&mut app, "telnet", mode, true);
        // Bez spacji: nadal ta emisja.
        let line = format!("DX de SP9XYZ: 14080.0 JA1XX {mode}/-10dB {time}Z");
        send(&mut app, &node, &[parse_dx_spot(&line).unwrap()]);
        check(&mut app, "telnet, no space", mode, true);
        let line = format!("DX de DK0TST-#: 14080.0 JA1XX {mode} -10 dB CQ {time}Z");
        send(&mut app, &node, &[parse_dx_spot(&line).unwrap()]);
        check(&mut app, "RBN", mode, true);
        let body = format!(
            r#"[{{"activator":"JA1XX","reference":"JP-0001","frequency":"14080.0","mode":"{mode}","spotter":"JA1YY","comments":""}}]"#
        );
        let now = jiff::Timestamp::now().as_second();
        send(
            &mut app,
            &node,
            &parse_pota_spots(body.as_bytes(), now).unwrap().value,
        );
        check(&mut app, "POTA", mode, true);
        let WsjtxMessage::Status(mut status) = s8_status("WSJT-X", 14_080_000) else {
            unreachable!()
        };
        status.mode = mode.to_string();
        let decode = WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ JA1XX PM95"));
        s8_feed(&mut app, vec![WsjtxMessage::Status(status), decode]);
        check(&mut app, "WSJT-X", mode, true);
        app.publish_local_spot("JA1XX", 14_080.0, mode);
        check(&mut app, "plugin", mode, true);
    }
    let line = format!("DX de SP9XYZ: 14020.0 JA1XX CW tnx for FT8 {time}Z");
    send(&mut app, &node, &[parse_dx_spot(&line).unwrap()]);
    check(&mut app, "CW after an FT8 QSO", "CW", false);
    assert!(failed.is_empty(), "{failed:#?}");
}

/// `A-MED-01`: po scaleniu emisję podaje najświeższe zgłoszenie, które ją zna. Komentarz człowieka
/// ze splitem zostaje przy wpisie, ale nie przywraca starej emisji.
#[tokio::test]
async fn v160_1d1_a_med_01_the_freshest_explicit_mode_wins_after_a_merge() {
    type Report = (&'static str, i64, bool, bool);
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let now = jiff::Timestamp::now().as_second();
    let report = |comment: &str, ago: i64, skimmer: bool, is_ft8: bool| {
        let mut spot = s9_spot("JA1XX", 14_080.0, comment);
        spot.received_at = now - ago;
        spot.is_ft8 = is_ft8;
        spot.is_skimmer = skimmer;
        if skimmer {
            spot.spotter = "DK0TST-#".to_string();
            spot.origin.source = SpotSource::Rbn;
        }
        spot
    };
    #[rustfmt::skip]
    let cases: [(&str, &[Report], &str, &str, bool, SpotCategory); 8] = [
        ("a person, then a skimmer", &[("RTTY UP 2", 300, false, false), ("CW 20 dB", 60, true, false)],
            "CW", "RTTY UP 2", false, SpotCategory::Cw),
        ("FT8, then CW", &[("FT8", 300, false, true), ("CW", 60, false, false)],
            "CW", "CW", false, SpotCategory::Cw),
        ("CW, then FT4", &[("CW UP 1", 300, false, false), ("FT4 -3 dB", 60, true, true)],
            "FT4", "CW UP 1", true, SpotCategory::Digital),
        ("no mode in the newer one", &[("FT4", 300, false, true), ("tnx QSO", 60, false, false)],
            "FT4", "tnx QSO", true, SpotCategory::Digital),
        ("no mode twice", &[("RTTY", 300, false, false), ("tnx", 200, false, false), ("", 60, false, false)],
            "RTTY", "tnx", false, SpotCategory::Digital),
        ("late older report", &[("CW", 60, false, false), ("SSB", 300, false, false)],
            "CW", "CW", false, SpotCategory::Cw),
        ("late report between", &[("CW", 300, false, false), ("tnx", 60, false, false), ("RTTY", 200, false, false)],
            "RTTY", "tnx", false, SpotCategory::Digital),
        ("only the FT8 flag", &[("", 300, false, true), ("tnx", 60, false, false)],
            "FT8", "tnx", true, SpotCategory::Digital),
    ];
    let mut failed = Vec::new();
    for (name, reports, mode, comment, is_ft8, category) in cases {
        app.cluster.spots.clear();
        for (comment, ago, skimmer, is_ft8) in reports {
            assert!(
                app.ingest_spot(report(comment, *ago, *skimmer, *is_ft8))
                    .is_accepted()
            );
        }
        assert_eq!(app.cluster.spots.len(), 1, "{name}");
        let spot = app.cluster.spots[0].clone();
        let rating = app.spot_rating(&spot);
        let facts = app.alert_facts(&spot, rating, None, now, |_: Condition| true);
        let seen = (
            first_mode(&app),
            spot.comment.as_str(),
            spot.is_ft8,
            facts.mode,
        );
        if seen != (mode.to_string(), comment, is_ft8, Some(category)) {
            failed.push(format!("{name}: {seen:?}"));
        }
        // Strojenie wpisuje do formularza tę samą emisję.
        app.tune_to_cluster_spot(&spot);
        if app.entry.mode != mode {
            failed.push(format!("{name}: tuned to {}", app.entry.mode));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Ocena w cache zależy od emisji wpisu: ten sam komentarz z inną emisją to inna ocena.
#[test]
fn v160_1d1_a_med_01_a_new_mode_refreshes_the_badge() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let now = jiff::Timestamp::now().as_second();
    let mut person = s9_spot("DL1AA", 14_020.0, "SSB UP 2");
    person.received_at = now - 300;
    assert!(app.ingest_spot(person).is_accepted());
    let spot = app.cluster.spots[0].clone();
    assert_ne!(app.cluster_spot_badge(&spot), SpotBadgeKind::Worked);
    let mut skimmer = s9_spot("DL1AA", 14_020.0, "CW 20 dB 25 WPM CQ");
    skimmer.is_skimmer = true;
    skimmer.received_at = now - 60;
    skimmer.origin.source = SpotSource::Rbn;
    assert!(app.ingest_spot(skimmer).is_accepted());
    let spot = app.cluster.spots[0].clone();
    assert_eq!(spot.comment, "SSB UP 2");
    assert_eq!(app.cluster_spot_badge(&spot), SpotBadgeKind::Worked);
}

/// `A-LOW-02`: automat to źródło albo sufiks `-#`, a nie słowo w komentarzu; filtr „HUMAN” listy
/// i warunek alertu „tylko ludzie” wybierają te same spoty, także po scaleniu.
#[test]
fn v160_1d1_a_low_02_the_human_filter_and_the_alert_condition_agree() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let now = jiff::Timestamp::now().as_second();
    let line = |text: &str, ago: i64| {
        let mut spot = parse_dx_spot(text).unwrap();
        spot.received_at = now - ago;
        spot
    };
    let person = "DX de SP9XYZ: 14025.0 JA1XX CW 25 WPM 1200Z";
    let blank = "DX de SP9XYZ: 14025.0 JA1XX  1200Z";
    let bps = "DX de SP9XYZ: 14025.0 JA1XX RTTY 45 BPS 1200Z";
    let skimmer = "DX de DK0TST-#: 14025.0 JA1XX CW 20 dB 25 WPM CQ 1200Z";
    let cases: [(&str, Vec<DxSpot>, bool); 7] = [
        ("WPM", vec![line(person, 60)], true),
        ("BPS", vec![line(bps, 60)], true),
        ("skimmer", vec![line(skimmer, 60)], false),
        (
            "two skimmers",
            vec![line(skimmer, 90), line(skimmer, 60)],
            false,
        ),
        (
            "person, skimmer",
            vec![line(person, 90), line(skimmer, 60)],
            true,
        ),
        (
            "blank, skimmer",
            vec![line(blank, 90), line(skimmer, 60)],
            true,
        ),
        (
            "person 20 min ago, skimmers since",
            vec![line(person, 1200), line(skimmer, 600), line(skimmer, 60)],
            true,
        ),
    ];
    let view: V150View = |app, ui| crate::gui::cluster_panel::render_cluster_body(app, ui);
    let mut failed = Vec::new();
    for (name, reports, human) in cases {
        app.cluster.spots.clear();
        for spot in reports {
            assert!(app.ingest_spot(spot).is_accepted());
        }
        let spot = app.cluster.spots[0].clone();
        let rating = app.spot_rating(&spot);
        let alert = app
            .alert_facts(&spot, rating, None, now, |_: Condition| true)
            .human;
        app.cluster.filter_source = "HUMAN".to_string();
        let ctx = egui::Context::default();
        let listed = shown(&ctx, &mut app, view, "JA1XX ⭐") > 0;
        if (alert, listed) != (human, human) {
            failed.push(format!("{name}: alert {alert}, list {listed}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // Program POTA zgłaszany przez skimmer nadal jest automatem.
    let mut pota = heard("JA2XX", 14_030.0, "POTA JP-0001 CW");
    pota.is_skimmer = true;
    pota.origin.source = AwardProgram::Pota.source();
    assert!(app.ingest_spot(pota).is_accepted());
    assert!(app.cluster.spots[0].is_skimmer);
}
