// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy statusów zawodów na spotach (`v1.6.0` `1C.3`).

use super::bandmap_status::bandmap_view;
use super::spot_status::status_app;
use super::*;
use crate::core::bandmap_view::{BandSource, BandmapConfig, BandmapPane};
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::bandmap::pane_view;
use crate::gui::bandmap_spots::JumpDirection;
use crate::gui::contest_spot_view::status_lines;
use crate::gui::spot_status::legend_text;
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::contest::ContestQuestion;
use crate::gui::state::spot_mark::SpotMark;

/// Program z dziennikiem testowym i trwającą sesją zawodów `name`; okno zawodów jest zamknięte.
pub(super) fn contest_app(dir: &std::path::Path, name: &str) -> Box<SpLogApp> {
    let mut app = status_app(dir);
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.cq_zone = 15;
    app.contest.name = name.to_string();
    app.start_contest_session();
    assert!(app.settle_needed(SETTLE));
    app
}

pub(super) const CQ_WW: &str = "CQ World Wide DX Contest (CW)";

/// Zapisuje QSO formularzem, tak jak operator.
fn work(app: &mut SpLogApp, call: &str, band: &str, mode: &str) {
    app.entry.callsign = call.to_string();
    app.on_callsign_changed();
    app.entry.band = band.to_string();
    app.entry.mode = mode.to_string();
    app.save_qso();
    assert!(app.settle_needed(SETTLE));
}

/// Liczba QSO sesji w migawce; `None` — statusów zawodów nie ma.
fn session_qsos(app: &SpLogApp) -> Option<usize> {
    app.cluster
        .contest
        .session
        .current()
        .map(|snapshot| snapshot.len())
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
        app.cluster.contest.session.loads(),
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

/// Spoty w CQ WW po QSO z `DL9ZZ` na 20 m: znak, kHz, emisja i oczekiwany dopisek.
const CQ_WW_SPOTS: [(&str, f64, &str, &str); 8] = [
    ("JA1XX", 14_010.0, "CW", " ⚑ ⭐"),
    ("DL9ZZ", 14_080.0, "CW", " ⊗"),
    // Stacja zrobiona przed zawodami liczy się od nowa.
    ("DL1AA", 14_150.0, "CW", " ✚"),
    // Własny kraj: 0 punktów, ale mnożnik.
    ("SP5ZZ", 14_220.0, "CW", " ⚑ ⭐"),
    ("DL3XX", 14_290.0, "FT8", " −"),
    ("DL2XX", 21_010.0, "CW", " ⚑⚑"),
    ("K2XX", 28_010.0, "CW", " ⚑⚑"),
    ("K3XX", 10_110.0, "CW", " −"),
];

/// CQ WW po pierwszym QSO, ze spotami [`CQ_WW_SPOTS`].
fn cq_ww_app(dir: &std::path::Path) -> Box<SpLogApp> {
    let mut app = contest_app(dir, CQ_WW);
    work(&mut app, "DL9ZZ", "20m", "CW");
    app.entry.callsign.clear();
    let spot = |(call, khz, mode, _): (&str, f64, &str, &str)| {
        let mut spot = s9_spot(call, khz, mode);
        spot.coords = Some([36.4, 138.4]);
        spot
    };
    app.cluster
        .spots
        .replace_all(CQ_WW_SPOTS.into_iter().map(spot).collect());
    app.config.bandmap = BandmapConfig {
        panes: vec![BandmapPane {
            source: BandSource::Fixed("20m".into()),
            ..BandmapPane::default()
        }],
        ..BandmapConfig::default()
    };
    app.cat.rig_state.frequency_hz = 14_000_000;
    app
}

fn cluster_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::cluster_panel::render_cluster_body(app, ui);
}

fn contest_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::contest::render_contest_body(app, ui);
}

fn map_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::world_map::render_world_map_content(app, ui);
}

/// Okno zawodów z rozwiniętą listą spotów.
fn open_contest_list(app: &mut SpLogApp) -> egui::Context {
    let ctx = egui::Context::default();
    let _ = v150_click(
        &ctx,
        app,
        contest_view,
        tr(key::CONTEST_SPOT_LIST, Language::En),
    );
    ctx
}

pub(super) fn shown(ctx: &egui::Context, app: &mut SpLogApp, view: V150View, text: &str) -> usize {
    let mut draw = view;
    s17g_warm_up(ctx, app, &mut draw);
    let shapes = s17g_frame(ctx, app, Vec::new(), &mut draw);
    s17g_text_rects(&shapes, text).len()
}

/// Tabela klastra, panorama, mapa świata i okno zawodów pokazują ten sam status zawodów, a nowy
/// kraj zachowuje symbol. Po wyłączeniu i po końcu sesji wraca status do dyplomów.
#[test]
fn v160_1c3_every_view_shows_the_contest_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let table = egui::Context::default();
    let band_map = egui::Context::default();
    let world = egui::Context::default();
    let window = open_contest_list(&mut app);
    for (call, khz, _, suffix) in CQ_WW_SPOTS {
        let text = format!("{call}{suffix}");
        assert_eq!(shown(&table, &mut app, cluster_view, &text), 1, "{text}");
        let on_20m = (14_000.0..14_350.0).contains(&khz);
        let expected = if on_20m { 2 } else { 0 };
        let found = shown(&band_map, &mut app, bandmap_view, &text);
        assert!(found >= expected, "{text}: band map {found}");
        // 30 m nie jest pasmem zawodów.
        let listed = usize::from(call != "K3XX");
        assert_eq!(shown(&window, &mut app, contest_view, &text), listed);
        assert!(shown(&world, &mut app, map_view, suffix.trim_start()) > 0);
    }
    let legend = legend_text(true, Language::En);
    assert!(legend.contains("⚑ multiplier") && legend.contains("⭐"));
    assert_eq!(shown(&band_map, &mut app, bandmap_view, &legend), 1);
    assert_eq!(shown(&world, &mut app, map_view, &legend), 1);

    app.config.cluster_spots.contest_status = false;
    assert_eq!(shown(&table, &mut app, cluster_view, "JA1XX ⭐"), 1);
    app.config.cluster_spots.contest_status = true;
    app.end_contest_session();
    app.poll_log_pipeline();
    assert_eq!(shown(&table, &mut app, cluster_view, "JA1XX ⭐"), 1);
    assert_eq!(shown(&table, &mut app, cluster_view, "DL1AA ✔"), 1);
    let legend = legend_text(false, Language::En);
    assert_eq!(shown(&band_map, &mut app, bandmap_view, &legend), 1);
    // Bez sesji okno zawodów wygląda jak dotąd.
    assert_eq!(shown(&window, &mut app, contest_view, "DL1AA ✔"), 1);
    assert_eq!(shown(&window, &mut app, contest_view, "K3XX"), 1);
}

/// Pluginy dostają w zawodach te same odznaki co poza nimi, a panorama SDR — kolor statusu
/// zawodów.
#[test]
fn v160_1c3_plugins_keep_the_award_badge_and_the_sdr_gets_the_contest_colour() {
    use crate::cluster::spot_info::{SDR_COLOR_MULT, SDR_COLOR_NEW_DXCC};
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let spot = s9_spot("JA1XX", 14_010.0, "CW");
    assert_eq!(app.cluster_spot_badge(&spot).id(), "new_dxcc");
    assert_eq!(app.spot_rating(&spot).mark().sdr_color(), SDR_COLOR_MULT);
    app.end_contest_session();
    app.poll_log_pipeline();
    let color = app.spot_rating(&spot).mark().sdr_color();
    assert_eq!(color, SDR_COLOR_NEW_DXCC);
}

/// Stacje paska 20 m i liczba ukrytych przez filtr.
fn listed(app: &mut SpLogApp) -> (Vec<String>, usize) {
    let version = app.cluster.spots.version();
    let index = &mut app.gui.windows.bandmap_spots;
    index.refresh(&app.cluster.spots, version);
    app.refresh_spot_statuses();
    let pane = pane_view(app, &app.config.bandmap.panes[0]);
    let calls = pane.spots.iter();
    let calls = calls.map(|n| app.cluster.spots[*n].dx_call.clone());
    (calls.collect(), pane.hidden)
}

/// Filtr zawodów działa na liście i panoramie i podaje liczbę ukrytych; filtr do dyplomów czeka
/// w tym czasie i wraca po sesji bez zmian.
#[test]
fn v160_1c3_the_contest_filter_replaces_the_award_filter_for_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.cluster.filter_status = "CUSTOM:worked".to_string();
    app.refresh_spot_statuses();
    assert_eq!(listed(&mut app).0.len(), 5, "the award filter waits");

    let table = egui::Context::default();
    let hidden = |count: usize| {
        Msg::new(key::CLUSTER_FILTER_STATUS_HIDDEN)
            .arg("count", count)
            .text(Language::En)
    };
    app.cluster.filter_contest = "MULTS".to_string();
    assert_eq!(shown(&table, &mut app, cluster_view, &hidden(4)), 1);
    assert_eq!(listed(&mut app), (vec!["JA1XX".into(), "SP5ZZ".into()], 3));
    app.cluster.filter_contest = "HIDE_DONE".to_string();
    assert_eq!(shown(&table, &mut app, cluster_view, &hidden(3)), 1);
    assert_eq!(listed(&mut app).1, 2);
    app.config.bandmap.ignore_status_filter = true;
    assert_eq!(listed(&mut app).1, 0, "switched off on the band map");
    app.config.bandmap.ignore_status_filter = false;

    let saved = app.ui_state_snapshot();
    let mut restarted = qso_form_test_app();
    restarted.apply_ui_state(&saved);
    assert_eq!(restarted.cluster.filter_contest, "HIDE_DONE");

    // Przycisk czyszczenia nie rusza filtra, którego teraz nie widać.
    app.cluster.show_filter_sidebar = true;
    let clear = tr(key::CLUSTER_FILTER_CLEAR_BTN, Language::En);
    let _ = v150_click(&table, &mut app, cluster_view, clear);
    assert_eq!(app.cluster.filter_contest, "ALL");
    assert_eq!(app.cluster.filter_status, "CUSTOM:worked");

    app.end_contest_session();
    app.poll_log_pipeline();
    app.refresh_spot_statuses();
    assert_eq!(listed(&mut app), (vec!["DL9ZZ".into(), "DL1AA".into()], 3));
}

/// Dopóki QSO sesji nie są wczytane, nie ma statusów zawodów ani żadnego filtra.
#[test]
fn v160_1c3_nothing_is_claimed_before_the_session_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.cluster.filter_status = "CUSTOM:worked".to_string();
    app.cluster.filter_contest = "MULTS".to_string();
    app.cluster.contest.session.reset();
    app.refresh_spot_statuses();
    assert_eq!(listed(&mut app).0.len(), 5);
    let spot = s9_spot("JA1XX", 14_010.0, "CW");
    let rating = app.spot_rating(&spot);
    assert_eq!(rating.contest, None);
    let loading = tr(key::CONTEST_SPOTS_LOADING, Language::En);
    assert_eq!(status_lines(&app, &spot, rating)[0], loading);
    app.entry.callsign = "DL9ZZ".to_string();
    assert_eq!(app.contest_entry_dupe(), Some(false));
}

/// Skok w zawodach wybiera mnożniki, a po zmianie ustawienia każdą stację do zrobienia.
#[tokio::test]
async fn v160_1c3_the_jump_goes_to_the_next_multiplier() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let mut visit = |every: bool| -> Vec<String> {
        app.config.cluster_spots.contest_jump_all = every;
        app.cat.rig_state.frequency_hz = 14_000_000;
        app.cluster.last_jump = None;
        let mut calls = Vec::new();
        for _ in 0..4 {
            app.jump_to_needed_spot(JumpDirection::Next);
            calls.push(app.entry.callsign.clone());
        }
        calls
    };
    assert_eq!(visit(false), ["JA1XX", "SP5ZZ", "JA1XX", "SP5ZZ"]);
    assert_eq!(visit(true), ["JA1XX", "DL1AA", "SP5ZZ", "JA1XX"]);

    app.config.cluster_spots.contest_jump_all = false;
    app.cat.rig_state.frequency_hz = 7_010_000;
    app.jump_to_needed_spot(JumpDirection::Next);
    assert_eq!(app.cat.rig_state.frequency_hz, 7_010_000);
    let message = app.gui.chrome.toasts.latest().map(|t| t.message.clone());
    let expected = "No station needed in the contest on 40m.";
    assert_eq!(message.as_deref(), Some(expected));
}

/// Tabela „dostępne teraz” liczy stacje pasm zawodów; klik ustawia filtr i pasmo, a radia i
/// formularza nie zmienia.
#[test]
fn v160_1c3_the_available_table_counts_and_filters_without_tuning() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.config.cluster_filter_current_band = true;
    let ctx = open_contest_list(&mut app);
    let rows = app.available_in_contest();
    let counts: Vec<_> = rows
        .iter()
        .map(|row| (row.band.as_str(), row.new_qsos, row.mults, row.possible))
        .collect();
    let expected = [
        ("160m", 0, 0, 0),
        ("80m", 0, 0, 0),
        ("40m", 0, 0, 0),
        ("20m", 3, 2, 0),
        ("15m", 1, 2, 0),
        ("10m", 1, 2, 0),
    ];
    assert_eq!(counts, expected);

    let before = (
        app.cat.rig_state.frequency_hz,
        app.entry.callsign.clone(),
        app.entry.band.clone(),
    );
    let _ = v150_click(&ctx, &mut app, contest_view, "20m, Multipliers: 2");
    assert_eq!(app.cluster.filter_contest, "MULTS");
    assert_eq!(app.cluster.filter_band_selection, "20m");
    assert!(!app.config.cluster_filter_current_band);
    let after = (
        app.cat.rig_state.frequency_hz,
        app.entry.callsign.clone(),
        app.entry.band.clone(),
    );
    assert_eq!(after, before, "nothing is tuned");
    // Obie listy pokazują tyle stacji, ile mówi liczba.
    let table = egui::Context::default();
    for (view, ctx) in [
        (cluster_view as V150View, &table),
        (contest_view as V150View, &ctx),
    ] {
        assert_eq!(shown(ctx, &mut app, view, "JA1XX ⚑ ⭐"), 1);
        assert_eq!(shown(ctx, &mut app, view, "SP5ZZ ⚑ ⭐"), 1);
        assert_eq!(shown(ctx, &mut app, view, "DL2XX ⚑⚑"), 0);
        assert_eq!(shown(ctx, &mut app, view, "DL1AA ✚"), 0);
    }
}

/// `DUPE!` w formularzu: w sesji według reguł i QSO zawodów, poza nią jak dotąd.
#[test]
fn v160_1c3_the_entry_warning_follows_the_contest() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "SP DX Contest");
    work(&mut app, "DL9ZZ", "20m", "CW");
    let ctx = egui::Context::default();
    let warned = |app: &mut SpLogApp, call: &str, band: &str, mode: &str| {
        app.entry.callsign = call.to_string();
        app.entry.band = band.to_string();
        app.entry.mode = mode.to_string();
        app.on_callsign_changed();
        let view: V150View = |app, ui| crate::gui::qso_entry::render_qso_entry_body(app, ui);
        shown(&ctx, app, view, "⚠ DUPE!") > 0
    };
    assert!(warned(&mut app, "DL9ZZ", "20m", "CW"));
    // Zrobiona przed zawodami.
    assert!(!warned(&mut app, "DL1AA", "20m", "CW"));
    // W SP DX inna emisja i inne pasmo to nowe QSO; `USB` i `SSB` to ta sama.
    assert!(!warned(&mut app, "DL9ZZ", "20m", "SSB"));
    assert!(!warned(&mut app, "DL9ZZ", "40m", "CW"));
    work(&mut app, "DL9ZZ", "20m", "USB");
    assert!(warned(&mut app, "DL9ZZ", "20m", "SSB"));

    app.end_contest_session();
    app.poll_log_pipeline();
    assert!(warned(&mut app, "DL1AA", "20m", "CW"), "as before");
}

/// Podpowiedź mówi, które mnożniki są nowe, które tylko możliwe i dlaczego, a potem podaje status
/// do dyplomów.
#[test]
fn v160_1c3_the_tooltip_explains_the_contest_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let lines = |app: &mut SpLogApp, call: &str, khz: f64, mode: &str| {
        let spot = s9_spot(call, khz, mode);
        let rating = app.spot_rating(&spot);
        status_lines(app, &spot, rating)
    };
    let expected = [
        "⚑ multiplier",
        "New multipliers: country Japan",
        "For awards: ⭐ new country (ATNO)",
    ];
    assert_eq!(lines(&mut app, "JA1XX", 14_010.0, "CW")[..3], expected);
    let double = &lines(&mut app, "DL2XX", 21_010.0, "CW")[1];
    let expected = "New multipliers: CQ zone 15, country Fed. Rep. of Germany";
    assert_eq!(double, expected);
    let why = |app: &mut SpLogApp, call: &str, khz: f64, mode: &str| {
        lines(app, call, khz, mode)[1].clone()
    };
    let text = |key| tr(key, Language::En);
    for (call, khz, mode, reason) in [
        ("DL9ZZ", 14_015.0, "CW", key::CONTEST_SPOTS_WHY_DUPE),
        ("DL1AA", 14_020.0, "CW", key::CONTEST_SPOTS_WHY_NO_NEW_MULT),
        ("DL3XX", 14_074.0, "FT8", key::CONTEST_SPOTS_WHY_MODE),
        ("K3XX", 10_110.0, "CW", key::CONTEST_SPOTS_WHY_BAND),
    ] {
        assert_eq!(why(&mut app, call, khz, mode), text(reason), "{call}");
    }

    // ARRL DX: stanu nie widać ze znaku, a stacja spoza W/VE się nie liczy.
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "ARRL International DX (CW)");
    let state = why(&mut app, "K2XX", 14_030.0, "CW");
    assert!(state.contains("US state or Canadian province"), "{state}");
    let own_side = why(&mut app, "DL2XX", 14_031.0, "CW");
    assert_eq!(own_side, text(key::CONTEST_SPOTS_WHY_STATION));

    // Zawody bez sprawdzonych reguł.
    app.config.custom_contests = vec![crate::core::station::CustomContest {
        name: "Club".to_string(),
        bands: vec!["20m".to_string()],
        ..Default::default()
    }];
    app.contest.name = "Club".to_string();
    app.start_contest_session();
    assert!(app.settle_needed(SETTLE));
    let club = why(&mut app, "K2XX", 14_030.0, "CW");
    assert_eq!(club, text(key::CONTEST_SPOTS_WHY_DUPES_ONLY));
    assert_eq!(app.contest_bands(), ["20m"]);
}

/// Wymiana z dawnego QSO jest tylko wskazówką: czytana w tle, nie zmienia „możliwego” na pewny.
#[test]
fn v160_1c3_an_older_exchange_is_only_a_hint() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "ARRL International DX (CW)");
    let mut old = QsoRecord::new("K2XX", "20m", "CW");
    old.journal_id = Some("DEFAULT".to_string());
    old.qso_date = "20240217".to_string();
    old.time_on = "120000".to_string();
    old.dxcc = Some(291);
    old.srx_string = Some("599 NY".to_string());
    old.contest_id = Some("ARRL-DX-CW".to_string());
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&old))
        .unwrap();
    assert!(app.settle_needed(SETTLE));
    let spot = s9_spot("K2XX", 14_030.0, "CW");
    let rating = app.spot_rating(&spot);
    assert_eq!(rating.contest, Some(ContestNeed::PossibleMult));
    let hint = "Last time this station sent: 599 NY (20240217, ARRL-DX-CW)";
    let deadline = std::time::Instant::now() + SETTLE;
    while !status_lines(&app, &spot, rating).contains(&hint.to_string()) {
        assert!(std::time::Instant::now() < deadline, "no hint");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(app.spot_rating(&spot), rating);
    // Inna stacja nie dostaje cudzej wymiany.
    let other = s9_spot("K4XX", 14_031.0, "CW");
    let lines = status_lines(&app, &other, app.listed_rating(0));
    assert!(lines.iter().all(|line| !line.contains("599 NY")));
}

/// Oceny z cache po dowolnych zmianach QSO sesji są takie jak policzone od nowa, a jedno QSO nie
/// ocenia od nowa całej listy.
#[test]
fn v160_1c3_cached_contest_statuses_stay_equal_to_a_fresh_assessment() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let calls = ["DL1AA", "JA1XX", "K2XX", "SP5ZZ", "DL2XX"];
    let mut seed = 11_usize;
    let mut next = move |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % n
    };
    for step in 0..60 {
        app.refresh_spot_statuses();
        let before = app.cluster.statuses.computed;
        let ids: Vec<i64> = rows(&mut app).iter().filter_map(|q| q.id).collect();
        if step % 3 == 2 {
            let id = ids[next(ids.len())];
            app.services
                .db
                .write_blocking(move |db| db.delete_qso(id))
                .unwrap();
            assert!(app.settle_needed(SETTLE));
        } else {
            let band = ["20m", "15m", "10m"][next(3)];
            work(&mut app, calls[next(calls.len())], band, "CW");
        }
        app.refresh_spot_statuses();
        let spots = app.cluster.spots.to_vec();
        for (spot, cached) in spots.iter().zip(&app.cluster.statuses.list) {
            let mode = app.spot_mode(spot);
            let mode = mode
                .as_ref()
                .map(crate::cluster::spot_info::SpotMode::log_mode);
            let fresh = app.assess_spot(&spot.dx_call, &spot.band, mode).rating;
            assert_eq!(*cached, fresh, "step {step}: {}", spot.dx_call);
        }
        let computed = app.cluster.statuses.computed - before;
        assert!(computed < spots.len() as u64, "step {step}: {computed}");
    }
    assert_eq!(app.cluster.contest.session.loads(), 1);
}

/// Lista w oknie zawodów rysuje tylko widoczne wiersze.
#[test]
fn v160_1c3_the_contest_window_draws_only_the_visible_spots() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let spots =
        (0..2_000).map(|n| s9_spot(&format!("DL{n}A"), 14_000.0 + f64::from(n) * 0.1, "CW"));
    app.cluster.spots.replace_all(spots.collect());
    let ctx = open_contest_list(&mut app);
    let tree = v150_settle(&ctx, &mut app, contest_view);
    let fill = tr(key::CONTEST_SPOT_FILL_ENTRY, Language::En);
    let buttons = tree.names_with_role(egui::accesskit::Role::Button);
    let rows = buttons.iter().filter(|name| *name == fill).count();
    assert!((3..20).contains(&rows), "{rows} rows drawn");
}

/// Czytnik ekranu dostaje pełną nazwę statusu, liczby tabeli i nazwane ustawienia w każdym języku.
#[test]
fn v160_1c3_a11y_the_contest_status_is_spoken() {
    use egui::accesskit::Role;
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.cluster.show_filter_sidebar = true;
    let window = open_contest_list(&mut app);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let mult = ContestNeed::Mult.name(lang);
        let atno = SpotBadgeKind::NewDxcc.name(lang);
        let spoken = format!("JA1XX, {mult}, {atno}");

        let tree = v150_settle(&egui::Context::default(), &mut app, bandmap_view);
        v150_assert_named("band map", &tree);
        assert!(tree.names_with_role(Role::Label).contains(&spoken));
        let canvas = tree.names_with_role(Role::Image).join("\n");
        let counted = format!("{mult}: 2");
        assert!(canvas.contains(&counted), "{lang:?}: {canvas}");

        let tree = v150_settle(&egui::Context::default(), &mut app, cluster_view);
        assert!(tree.names_with_role(Role::Button).contains(&spoken));
        let combos = tree.names_with_role(Role::ComboBox);
        let status = crate::gui::a11y::clean_name(tr(key::CLUSTER_FILTER_STATUS, lang));
        let named = |c: &String| crate::gui::a11y::clean_name(c) == status;
        assert!(combos.iter().any(named), "{lang:?}: {combos:?}");

        let tree = v150_settle(&window, &mut app, contest_view);
        v150_assert_named("contest window", &tree);
        let buttons = tree.names_with_role(Role::Button);
        let cell = format!("20m, {}: 2", tr(key::CONTEST_SPOTS_COL_MULTS, lang));
        assert!(buttons.contains(&cell), "{lang:?}: {buttons:?}");
    }
}

/// Konfiguracja sprzed zmiany włącza statusy zawodów; wybór operatora przechodzi przez plik.
#[test]
fn v160_1c3_the_contest_settings_have_defaults_for_an_old_configuration() {
    use crate::core::station::ClusterSpotSettings;
    let old: ClusterSpotSettings = serde_json::from_str(r#"{"max_age_minutes": 30}"#).unwrap();
    assert!(old.contest_status && !old.contest_jump_all);
    let own = ClusterSpotSettings {
        contest_status: false,
        contest_jump_all: true,
        ..old
    };
    let text = serde_json::to_string(&own).unwrap();
    let read: ClusterSpotSettings = serde_json::from_str(&text).unwrap();
    assert!(!read.contest_status && read.contest_jump_all);
}

fn theme_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::theme_customizer::render_theme_customizer(app, ui.ctx());
}

/// Kolory, w których widok rysuje tekst `text`.
fn text_colors(app: &mut SpLogApp, view: V150View, text: &str) -> Vec<egui::Color32> {
    fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Text(t) => {
                let sections = t.galley.job.sections.iter();
                let sections = sections.filter(|s| {
                    t.galley.job.text[s.byte_range.start.0..s.byte_range.end.0] == *text
                });
                out.extend(sections.map(|s| s.format.color));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, text, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let preset = app.gui.appearance.theme_preset;
    let custom = app.config.theme_custom;
    crate::gui::theme::ensure_applied_custom(&ctx, preset, 1.0, &custom, &app.spot_palette());
    let mut draw = view;
    s17g_warm_up(&ctx, app, &mut draw);
    let mut out = Vec::new();
    for clipped in s17g_frame(&ctx, app, Vec::new(), &mut draw) {
        walk(&clipped.shape, text, &mut out);
    }
    out
}

/// `B-LOW-02`: kolor na panoramie SDR nie zależy od motywu programu.
#[test]
fn v160_1d1_b_low_02_the_theme_does_not_change_the_panadapter() {
    use crate::core::station::SpotColorSet;
    use crate::gui::theme::ThemePreset;
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let own = &mut app.config.spot_colors.own;
    own.insert("mult".to_string(), [255, 230, 90]);
    for set in SpotColorSet::ALL {
        app.config.spot_colors.set = set;
        for mark in SpotMark::all() {
            let colors = ThemePreset::ALL.map(|preset| {
                app.gui.appearance.theme_preset = preset;
                app.sdr_spot_color(mark)
            });
            assert!(
                colors.iter().all(|c| *c == colors[0]),
                "{set:?} {mark:?}: {colors:08X?}"
            );
        }
    }
    let mult = SpotMark::Contest {
        need: ContestNeed::Mult,
        atno: false,
    };
    assert_eq!(app.sdr_spot_color(mult), 0xFFFF_E65A);
}

/// Własny kolor statusu jest taki sam w tabeli klastra, na panoramie, mapie świata, w oknie
/// zawodów, w legendzie i na panoramie SDR. Bez wyboru panorama SDR ma swój stały kolor.
#[test]
fn v160_1c3_own_colours_are_the_same_in_every_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    let own = [1, 230, 200, 255];
    let mult = SpotMark::Contest {
        need: ContestNeed::Mult,
        atno: true,
    };
    let theme = mult.color(&app.gui.appearance.theme_preset.palette());
    let row = "JA1XX ⚑ ⭐";
    assert_eq!(text_colors(&mut app, cluster_view, row), [theme]);
    assert_eq!(app.sdr_spot_color(mult), mult.sdr_color());

    app.config.cluster_spots.contest_status = true;
    let colors = &mut app.config.spot_colors.own;
    colors.insert("mult".to_string(), [own[0], own[1], own[2]]);
    assert_eq!(app.sdr_spot_color(mult), 0xFF01_E6C8);
    let mut wrong = Vec::new();
    let mut expect = |app: &mut SpLogApp, name: &str, view: V150View, text: &str| {
        let colors = text_colors(app, view, text);
        if colors.is_empty() || colors.iter().any(|color| color.to_array() != own) {
            wrong.push(format!("{name}, {text}: {colors:?}"));
        }
    };
    expect(&mut app, "cluster", cluster_view, row);
    expect(&mut app, "band map", bandmap_view, row);
    expect(&mut app, "world map", map_view, "⚑ ⭐");
    let open_list: V150View = |app, ui| {
        crate::gui::contest_spot_view::render_spot_list(app, ui);
    };
    expect(&mut app, "contest window", open_list, row);
    let legend = "⚑ multiplier";
    expect(&mut app, "band map legend", bandmap_view, legend);
    expect(&mut app, "world map legend", map_view, legend);
    assert_eq!(wrong, Vec::<String>::new());
}

/// Okno wyglądu: zestaw, powód odrzucenia koloru, ostrzeżenie o podobnych kolorach, reset jednego
/// i wszystkich. Wybór jest w zapisywanej konfiguracji.
#[test]
fn v160_1c3_the_theme_window_edits_the_status_colours() {
    use crate::core::station::SpotColorSet;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.open_theme_customizer([56, 189, 248]);
    let ctx = egui::Context::default();
    let _ = v150_click(&ctx, &mut app, theme_view, "Colour-blind safe");
    assert_eq!(app.config.spot_colors.set, SpotColorSet::ColorBlind);
    assert_eq!(
        app.snapshot_config().spot_colors.set,
        SpotColorSet::ColorBlind
    );

    let own = &mut app.config.spot_colors.own;
    own.insert("new_band".to_string(), [20, 30, 60]);
    own.insert("new_dxcc".to_string(), [0x56, 0xB4, 0xE8]);
    let rejected = "new band: the contrast with the background is 1.1:1, at least 4.5:1 is needed. \
                    The theme colour is used instead.";
    let similar = "Almost the same colour: ⭐ new country (ATNO) and ♦ new mode. Only the symbol \
                   tells them apart.";
    assert_eq!(shown(&ctx, &mut app, theme_view, rejected), 1);
    assert_eq!(shown(&ctx, &mut app, theme_view, similar), 1);

    let restore = "Restore the status colour: new country (ATNO)";
    let _ = v150_click(&ctx, &mut app, theme_view, restore);
    let left: Vec<_> = app.config.spot_colors.own.keys().cloned().collect();
    assert_eq!(left, ["new_band"]);
    assert_eq!(shown(&ctx, &mut app, theme_view, similar), 0);
    let all = "Remove all own status colours";
    let _ = v150_click(&ctx, &mut app, theme_view, all);
    assert!(app.config.spot_colors.own.is_empty());
    assert_eq!(app.config.spot_colors.set, SpotColorSet::ColorBlind);
}

/// Próbki i przyciski mają nazwy ze statusem w każdym języku.
#[test]
fn v160_1c3_a11y_the_status_colours_are_named() {
    let mut app = qso_form_test_app();
    app.open_theme_customizer([56, 189, 248]);
    app.config
        .spot_colors
        .own
        .insert("mult".to_string(), [255, 200, 0]);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let tree = v150_settle(&egui::Context::default(), &mut app, theme_view);
        v150_assert_named("theme window", &tree);
        let mut names = tree.names_with_role(egui::accesskit::Role::Button);
        names.extend(tree.names_with_role(egui::accesskit::Role::ColorWell));
        for title in [key::THEME_SPOTS_COLOR_OF, key::THEME_SPOTS_RESET_OF] {
            let name = Msg::new(title).arg("status", ContestNeed::Mult.name(lang));
            let name = name.text(lang);
            assert!(names.contains(&name), "{lang:?}: {name} in {names:?}");
        }
    }
}

fn toast(app: &SpLogApp) -> Option<String> {
    app.gui
        .chrome
        .toasts
        .latest()
        .map(|toast| toast.message.clone())
}

/// `D-12-MED-06`: póki QSO sesji się wczytują, skok nie stroi według dyplomów.
#[tokio::test]
async fn v160_7b_the_jump_waits_for_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.cluster.contest.session.reset();
    app.refresh_spot_statuses();
    app.jump_to_needed_spot(JumpDirection::Next);
    assert_eq!(app.cat.rig_state.frequency_hz, 14_000_000);
    assert_eq!(app.entry.callsign, "");
    let loading = tr(key::CONTEST_SPOTS_LOADING, Language::En);
    assert_eq!(toast(&app).as_deref(), Some(loading));
    assert!(app.settle_needed(SETTLE));
    app.refresh_spot_statuses();
    app.jump_to_needed_spot(JumpDirection::Next);
    assert_eq!(app.entry.callsign, "JA1XX");
}

/// `D-12-MED-09`: stacja zgłoszona na dwóch częstotliwościach to jedna łączność do zrobienia.
#[test]
fn v160_7b_the_available_table_counts_a_station_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.refresh_spot_statuses();
    let before = app.available_in_contest();
    let on_20m = before.iter().find(|row| row.band == "20m").unwrap();
    assert_eq!((on_20m.new_qsos, on_20m.mults), (3, 2));
    let mut spots = app.cluster.spots.iter().cloned().collect::<Vec<_>>();
    let mut again = s9_spot("ja1xx", 14_035.0, "CW");
    again.coords = Some([36.4, 138.4]);
    spots.push(again);
    app.cluster.spots.replace_all(spots);
    app.refresh_spot_statuses();
    let numbers = |rows: &[crate::gui::contest_spot_view::AvailableOnBand]| {
        let rows = rows.iter();
        rows.map(|row| (row.band.clone(), row.new_qsos, row.mults, row.possible))
            .collect::<Vec<_>>()
    };
    app.refresh_spot_statuses();
    assert_eq!(numbers(&app.available_in_contest()), numbers(&before));
}

/// Tabela jest w każdej klatce, więc klucz stacji liczy się tylko raz, razem z oceną spotu.
#[test]
fn v160_7b_the_available_table_does_not_work_again_in_every_frame() {
    use crate::core::contest_spot::CONTACT_KEYS;
    let dir = tempfile::tempdir().unwrap();
    let mut app = cq_ww_app(dir.path());
    app.refresh_spot_statuses();
    assert!(
        app.available_in_contest()
            .iter()
            .any(|row| row.new_qsos > 0)
    );
    let before = CONTACT_KEYS.get();
    for _ in 0..3 {
        app.refresh_spot_statuses();
        let _ = app.available_in_contest();
    }
    assert_eq!(CONTACT_KEYS.get(), before);
}

/// `D-12-MED-10`: podpowiedzi dla wielu stacji to najwyżej jeden odczyt naraz.
#[test]
fn v160_7b_exchange_hints_do_not_start_a_thread_per_call() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "ARRL International DX (CW)");
    let calls: Vec<String> = (0..20)
        .map(|n| format!("K{}A{}", n % 10, (b'A' + n) as char))
        .collect();
    let rows = calls.clone();
    app.services
        .db
        .write_blocking(move |db| {
            for call in &rows {
                let mut old = QsoRecord::new(call, "20m", "CW");
                old.journal_id = Some("DEFAULT".to_string());
                old.qso_date = "20240217".to_string();
                old.time_on = "120000".to_string();
                old.srx_string = Some(format!("599 {call}"));
                db.insert_qso(&old)?;
            }
            Ok(())
        })
        .unwrap();
    assert!(app.settle_needed(SETTLE));
    let deadline = std::time::Instant::now() + SETTLE;
    loop {
        let found: Vec<_> = calls
            .iter()
            .filter_map(|call| app.previous_exchange(call))
            .collect();
        if found.len() == calls.len() {
            for (call, found) in calls.iter().zip(&found) {
                assert_eq!(found.exchange, format!("599 {call}"));
            }
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{} hints",
            found.len()
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reads = app.cluster.contest.previous_exchange.borrow().reads;
    assert!(reads <= 3, "{reads} reads for one list");
}

/// `D-12-MED-07`, `G-12-MED-07`: zerowanie numerów pyta i daje się cofnąć.
#[test]
fn v160_7b_the_numbering_is_reset_only_after_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "CQ WPX Contest (CW)");
    app.contest.stx = 157;
    let ctx = egui::Context::default();
    let text = |name| tr(name, Language::En);
    let _ = v150_click(
        &ctx,
        &mut app,
        contest_view,
        text(key::CONTEST_RESET_NUMBERING),
    );
    assert_eq!(app.contest.stx, 157, "only a question so far");
    let _ = v150_click(
        &ctx,
        &mut app,
        contest_view,
        text(key::CONTEST_RESET_CONFIRM),
    );
    assert_eq!(app.contest.stx, 1);
    let _ = v150_click(&ctx, &mut app, contest_view, text(key::LOG_UNDO));
    assert_eq!(app.contest.stx, 157);
}

/// `D-12-MED-08`: usunięcie własnych zawodów pyta, uprzedza o trwającej sesji i daje się cofnąć.
#[test]
fn v160_7b_a_custom_contest_is_deleted_only_after_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), CQ_WW);
    for name in ["Club A", "Club B"] {
        app.config
            .custom_contests
            .push(crate::core::station::CustomContest {
                name: name.to_string(),
                exchange_format: "RST+SERIAL".to_string(),
                points_per_qso: 1,
                bands: Vec::new(),
                description: String::new(),
            });
    }
    app.contest.name = "Club A".to_string();
    let before = app.config.custom_contests.clone();
    app.contest.question = Some(ContestQuestion::DeleteCustom(0, "Club A".to_string()));
    let ctx = egui::Context::default();
    let ask = Msg::new(key::CONTEST_DELETE_ASK_USED)
        .arg("name", "Club A")
        .text(Language::En);
    // Kopia nazwy zostaje w pytaniu, więc zmiana listy nie usunie innych zawodów.
    app.config.custom_contests.swap(0, 1);
    assert_eq!(app.config.custom_contests.len(), 2);
    app.confirm_contest_question();
    assert_eq!(app.config.custom_contests, [before[1].clone()]);
    app.undo_contest_change();
    assert_eq!(
        app.config.custom_contests,
        [before[1].clone(), before[0].clone()]
    );
    app.contest.question = Some(ContestQuestion::DeleteCustom(0, "Club A".to_string()));
    app.contest.show_custom_editor = true;
    let editor: V150View =
        |app, ui| crate::gui::contest::render_custom_contest_editor(app, ui.ctx());
    assert!(shown(&ctx, &mut app, editor, &ask) > 0);
}

/// `D-05-MED-03`: w M/2 każde pasmo dostaje własne numery od 001, także po zmianie pasma.
#[test]
fn v160_7b_each_band_has_its_own_numbers_in_cq_wpx_multi_two() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "CQ WPX Contest (CW)");
    if let Some(session) = app.contest.session.as_mut() {
        session.categories.operator = "MULTI-OP".to_string();
        session.categories.transmitter = "TWO".to_string();
    }
    for (call, band) in [
        ("DL1ABC", "20m"),
        ("DL2ABC", "40m"),
        ("DL3ABC", "20m"),
        ("DL4ABC", "40m"),
    ] {
        work(&mut app, call, band, "CW");
    }
    let rows = app
        .services
        .db
        .read_blocking(crate::core::database::LogDatabase::get_all_qsos)
        .unwrap();
    let number = |call: &str| {
        let row = rows
            .iter()
            .find(|q| q.callsign == call && q.contest_id.is_some());
        row.and_then(|q| q.stx).unwrap()
    };
    let numbers = ["DL1ABC", "DL2ABC", "DL3ABC", "DL4ABC"].map(number);
    assert_eq!(numbers, [1, 1, 2, 2]);
    assert_eq!((app.next_serial("20m"), app.next_serial("15m")), (3, 1));
}

/// `D-12-MED-09`: dwie stacje z tym samym nowym mnożnikiem to jeden mnożnik do zdobycia.
#[test]
fn v160_7c_the_available_table_counts_different_multipliers() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "CQ WPX Contest (CW)");
    let spots = [
        ("DL9AAA", 14_010.0),
        ("DL9BBB", 14_020.0),
        ("DK1AAA", 14_030.0),
    ];
    let spots = spots.map(|(call, khz)| s9_spot(call, khz, "CW"));
    app.cluster.spots.replace_all(spots.to_vec());
    app.refresh_spot_statuses();
    let rows = app.available_in_contest();
    let on_20m = rows.iter().find(|row| row.band == "20m").unwrap();
    assert_eq!((on_20m.new_qsos, on_20m.mults), (3, 2));
}

/// `RD-2-LOW-06`: po nowym QSO nie da się cofnąć zerowania, bo numery by się powtórzyły.
#[test]
fn v160_7c_a_reset_cannot_be_undone_after_the_next_contact() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "CQ WPX Contest (CW)");
    app.contest.stx = 157;
    app.contest.question = Some(ContestQuestion::ResetNumbering);
    app.confirm_contest_question();
    assert!(app.contest.undo.is_some());
    work(&mut app, "DL1ABC", "20m", "CW");
    assert!(app.contest.undo.is_none());
    assert_eq!(app.contest.stx, 2);
}

/// `RD-2-MED-04`: z dwóch wpisów o tej samej nazwie znika ten, przy którym kliknięto „Usuń”.
#[test]
fn v160_7c_the_chosen_contest_is_deleted_even_with_the_same_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), CQ_WW);
    for points in [1, 2] {
        let contest = crate::core::station::CustomContest {
            name: "Club A".to_string(),
            points_per_qso: points,
            ..crate::core::station::CustomContest::default()
        };
        app.config.custom_contests.push(contest);
    }
    app.contest.question = Some(ContestQuestion::DeleteCustom(1, "Club A".to_string()));
    app.confirm_contest_question();
    let left: Vec<u32> = app
        .config
        .custom_contests
        .iter()
        .map(|contest| contest.points_per_qso)
        .collect();
    assert_eq!(left, [1]);
}

/// `RD-2-MED-08`: po zmianie kategorii i w sesji z `1.5.0` następny numer wynika z QSO sesji.
#[test]
fn v160_7c_the_numbers_follow_the_log_after_a_category_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = contest_app(dir.path(), "CQ WPX Contest (CW)");
    let category = |app: &mut SpLogApp, transmitter: &str| {
        if let Some(session) = app.contest.session.as_mut() {
            session.categories.operator = "MULTI-OP".to_string();
            session.categories.transmitter = transmitter.to_string();
        }
        app.contest_session_changed();
    };
    category(&mut app, "TWO");
    for (call, band) in [("DL1ABC", "20m"), ("DL2ABC", "20m"), ("DL3ABC", "40m")] {
        work(&mut app, call, band, "CW");
    }
    assert_eq!((app.next_serial("20m"), app.next_serial("40m")), (3, 2));
    category(&mut app, "ONE");
    assert_eq!((app.next_serial("20m"), app.next_serial("15m")), (3, 3));
    work(&mut app, "DL4ABC", "15m", "CW");
    assert_eq!(app.next_serial("20m"), 4);
    category(&mut app, "TWO");
    assert_eq!((app.next_serial("15m"), app.next_serial("40m")), (4, 2));

    // `1.5.0` zapisywała w sesji M/2 tylko wspólny licznik.
    let mut state = app.ui_state_snapshot();
    if let Some(session) = state.contest_session.as_mut() {
        session.band_serials.clear();
    }
    state.contest_next_serial = 5;
    app.apply_ui_state(&state);
    assert_eq!((app.next_serial("20m"), app.next_serial("10m")), (3, 1));
}
