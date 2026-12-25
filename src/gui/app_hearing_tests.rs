// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Kto mnie słyszy” w programie: skimmery RBN, zmiana znaku, zakładka PSK Reporter.

use super::spot_alerts::{node, now, send};
use super::spot_status::status_app;
use super::*;
use crate::cloud::psk_reporter::QueryEvent;
use crate::cluster::telnet::{DxSpot, parse_dx_spot};
use crate::core::feed::FeedError;
use crate::core::hearing::{Heard, HeardColumn, HeardSource};
use crate::core::i18n::{Language, key, tr};

pub(super) fn skimmer_line(skimmer: &str, call: &str, snr: i16) -> DxSpot {
    let time = jiff::Timestamp::now().strftime("%H%M");
    let line = format!(
        "DX de {skimmer}-#:  14025.0  {call}        CW    {snr} dB  25 WPM  CQ      {time}Z"
    );
    parse_dx_spot(&line).unwrap()
}

pub(super) fn psk(receiver: &str, sender: &str, locator: &str) -> Heard {
    Heard {
        receiver: receiver.to_string(),
        locator: Some(locator.to_string()),
        sender: sender.to_string(),
        frequency_hz: 14_025_000,
        at: now() - 120,
        mode: "CW".to_string(),
        snr_db: Some(-7),
        source: HeardSource::PskReporter,
    }
}

pub(super) fn reports(call: &str, reports: Vec<Heard>) -> QueryEvent {
    let call = call.to_string();
    QueryEvent::Reports { call, reports }
}

fn receivers(app: &mut SpLogApp) -> Vec<String> {
    app.refresh_hearing_rows();
    let mut calls: Vec<String> = app
        .hearing
        .rows
        .iter()
        .map(|row| row.heard.receiver.clone())
        .collect();
    calls.sort();
    calls
}

/// Każdy skimmer jest osobno, choć lista spotów scala je w jeden wpis; cudze znaki i własny
/// skimmer nie wchodzą.
#[test]
fn v160_3a_every_skimmer_that_hears_the_station_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.poll_hearing();
    let node = node(&mut app);
    let spots = [
        skimmer_line("DL8TST", "SP6INA", 12),
        skimmer_line("DL8TST-2", "SP6INA", 20),
        skimmer_line("G4TST", "SP6INA/P", 5),
        skimmer_line("G4TST", "SP9ABC", 5),
        skimmer_line("SP6INA", "SP6INA", 40),
    ];
    send(&mut app, &node, &spots);
    assert_eq!(receivers(&mut app), ["DL8TST", "DL8TST-2", "G4TST"]);
    let row = app.hearing.rows.iter();
    let row = row.clone().find(|row| row.heard.receiver == "DL8TST-2");
    let row = row.unwrap();
    assert_eq!((row.heard.snr_db, row.band), (Some(20), "20m"));
    assert_eq!(row.heard.source, HeardSource::Rbn);
    assert_eq!(row.distance_km, None, "RBN gives no locator");
}

/// Zmiana znaku stacji usuwa zgłoszenia poprzedniego i spóźnioną odpowiedź dla niego.
#[test]
fn v160_3a_reports_of_another_station_call_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.poll_hearing();
    let old = || reports("SP6INA", vec![psk("G4TST", "SP6INA/P", "IO91")]);
    app.accept_reports(old(), now());
    assert_eq!(receivers(&mut app), ["G4TST"]);
    app.config.station.callsign = "SP9NEW".to_string();
    app.poll_hearing();
    assert_eq!(receivers(&mut app), Vec::<String>::new());
    app.accept_reports(old(), now());
    assert_eq!(receivers(&mut app), Vec::<String>::new());
}

/// Odbiór jest domyślnie wyłączony, stare ustawienia go nie włączają, a błąd nie usuwa danych.
#[test]
fn v160_3a_reception_is_off_by_default_and_an_error_keeps_the_reports() {
    let defaults = crate::core::station::AppConfig::default();
    assert!(!defaults.data_sources.psk_reception);
    let mut old = serde_json::to_value(&defaults).unwrap();
    old["psk_reporter_enabled"] = true.into();
    old.as_object_mut().unwrap().remove("data_sources");
    let read: crate::core::station::AppConfig = serde_json::from_value(old).unwrap();
    assert!(
        !read.data_sources.psk_reception,
        "the old switch is no consent"
    );
    assert_eq!(read.station.callsign, defaults.station.callsign);

    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.config.data_sources.psk_reception = true;
    app.poll_hearing();
    assert!(app.hearing.query.is_none(), "no network in tests");
    app.accept_reports(
        reports("SP6INA", vec![psk("G4TST", "SP6INA", "IO91")]),
        now(),
    );
    app.accept_reports(QueryEvent::Failed(FeedError::Status(500)), now());
    assert_eq!(receivers(&mut app), ["G4TST"]);
    assert_eq!(app.hearing.error, Some(FeedError::Status(500)));
}

/// Zakładka w każdym języku mówi, co wychodzi, pokazuje podsumowanie i wiersz; kontrolki mają
/// nazwy, a klik nagłówka sortuje.
#[test]
fn v160_3a_the_psk_reporter_tab_shows_who_hears_me() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    app.config.data_sources.psk_reception = true;
    app.poll_hearing();
    app.accept_reports(
        reports("SP6INA", vec![psk("G4TST", "SP6INA", "IO91")]),
        now(),
    );
    let view: V150View = |app, ui| {
        crate::gui::hearing_view::render(app, ui);
    };
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
        assert_eq!(tree.unnamed_controls().len(), 0, "{lang:?}");
        let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| view(app, ui);
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        for text in ["G4TST", "-7 dB", "PSK Reporter", "20m"] {
            assert!(
                !s17g_text_rects(&shapes, text).is_empty(),
                "{lang:?} {text}"
            );
        }
        let hint = crate::core::i18n::Msg::new(key::HEARING_SWITCH_HINT)
            .arg("call", "SP6INA")
            .text(lang);
        assert_eq!(s17g_text_rects(&shapes, &hint).len(), 1, "{lang:?}");
    }
    app.gui.appearance.language = Language::En;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| view(app, ui);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let country = tr(key::GEO_COUNTRY, Language::En);
    s17g_click_text(&ctx, &mut app, country, 0, &mut draw);
    assert_eq!(app.hearing.view.column, HeardColumn::Country);
}

/// Klatka bierze gotowe wiersze: bez zmiany danych nic nie jest liczone od nowa.
#[test]
fn v160_3a_a_frame_does_not_rebuild_the_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.station.callsign = "SP6INA".to_string();
    app.poll_hearing();
    app.accept_reports(
        reports("SP6INA", vec![psk("G4TST", "SP6INA", "IO91")]),
        now(),
    );
    app.refresh_hearing_rows();
    app.hearing.rows[0].country = "FROM-CACHE".to_string();
    app.refresh_hearing_rows();
    assert_eq!(app.hearing.rows[0].country, "FROM-CACHE");
    app.accept_reports(
        reports("SP6INA", vec![psk("F4TST", "SP6INA", "JN18")]),
        now(),
    );
    app.refresh_hearing_rows();
    assert!(
        app.hearing
            .rows
            .iter()
            .all(|row| row.country != "FROM-CACHE")
    );
}
