// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy statusu spotów w interfejsie (`v1.6.0` #1, `1C.2`): ustawienia oceny, wspólny cache,
//! podpowiedź z powodem, legenda i filtr statusu.

use super::*;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::spot_need::{NeedRules, SpotConfirmation};
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::SpotBadgeKind::{
    NewBand, NewDxcc, NewMode, NewSlot, Standard, Unconfirmed, Worked,
};
use crate::gui::state::spot_filter::{StatusFilter, StatusSet};
use crate::gui::state::spot_mark::SpotMark;
use std::fmt::Write as _;

/// Kraje testowe: Polska, Niemcy, USA i Japonia.
pub(super) fn prefixes() -> PrefixMatcher {
    let dir = tempfile::tempdir().unwrap();
    let (dat, csv) = (dir.path().join("cty.dat"), dir.path().join("cty.csv"));
    let countries = [
        ("Poland", "SP", 269, "EU", 51.1, -17.0),
        ("Fed. Rep. of Germany", "DL", 230, "EU", 51.0, -10.0),
        ("United States", "K", 291, "NA", 37.6, 91.9),
        ("Japan", "JA", 339, "AS", 36.4, -138.4),
    ];
    let mut dat_text = String::new();
    let mut csv_text = String::new();
    for (name, prefix, dxcc, continent, lat, lon) in countries {
        writeln!(
            dat_text,
            "{name}:  15:  28:  {continent}:   {lat:.2}:   {lon:.2}:    -1.0:  {prefix}:\n    {prefix};"
        )
        .unwrap();
        writeln!(
            csv_text,
            "{prefix},{name},{dxcc},{continent},15,28,{lat:.2},{lon:.2},-1.0,{prefix};"
        )
        .unwrap();
    }
    std::fs::write(&dat, dat_text).unwrap();
    std::fs::write(&csv, csv_text).unwrap();
    PrefixMatcher::load_from_country_files(&dat, Some(&csv))
        .unwrap()
        .0
}

/// Dziennik: Niemcy na 20 m CW (karta) i na 40 m SSB (LoTW), USA na 20 m CW (eQSL).
fn journal() -> Vec<QsoRecord> {
    [
        ("DL1AA", "20m", "CW", 230, "card"),
        ("DL1AB", "40m", "SSB", 230, "lotw"),
        ("K1AA", "20m", "CW", 291, "eqsl"),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (call, band, mode, dxcc, confirmed))| {
        let mut q = QsoRecord::new(call, band, mode);
        q.qso_date = format!("202501{:02}", n + 1);
        q.time_on = "120000".to_string();
        q.dxcc = Some(dxcc);
        q.journal_id = Some("DEFAULT".to_string());
        match confirmed {
            "card" => q.qsl_rcvd = "Y".to_string(),
            "lotw" => q.lotw_qsl_rcvd = "Y".to_string(),
            _ => q.eqsl_qsl_rcvd = "Y".to_string(),
        }
        q
    })
    .collect()
}

/// Program z dziennikiem [`journal`], bez wczytanych liczników.
pub(super) fn unloaded_app(dir: &std::path::Path) -> Box<SpLogApp> {
    LogDatabase::open(dir.join("SPLogbook.db"))
        .unwrap()
        .batch_insert_qsos(&journal())
        .unwrap();
    let mut app = Box::new(file_backed_app(dir));
    app.paths.config_file_path = dir.join("station_config.json");
    // Wspólne z zapisem QSO, który uzupełnia kraj i strefę.
    app.services.prefix_matcher.replace_rules_from(prefixes());
    app.gui.appearance.language = Language::En;
    app
}

pub(super) fn status_app(dir: &std::path::Path) -> Box<SpLogApp> {
    let mut app = unloaded_app(dir);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app
}

/// Po jednym spocie na status (przy domyślnych ustawieniach).
pub(super) const SPOTS: [(&str, f64, &str, SpotBadgeKind); 7] = [
    ("JA1XX", 14_010.0, "CW", NewDxcc),
    ("DL2XX", 21_010.0, "CW", NewBand),
    ("DL3XX", 14_074.0, "FT8", NewMode),
    ("DL4XX", 7_010.0, "CW", NewSlot),
    ("DL1AA", 14_020.0, "CW", Worked),
    ("K2XX", 14_030.0, "CW", Unconfirmed),
    ("DL5XX", 14_040.0, "CW", Standard),
];

pub(super) fn list_spots(app: &mut SpLogApp) {
    app.cluster.spots.replace_all(
        SPOTS
            .iter()
            .map(|(call, khz, comment, _)| s9_spot(call, *khz, comment))
            .collect(),
    );
}

fn badge(app: &mut SpLogApp, call: &str, khz: f64, mode: &str) -> SpotBadgeKind {
    app.cluster_spot_badge(&s9_spot(call, khz, mode))
}

/// Każde ustawienie oceny zmienia odznaki od razu, bez ponownego wczytania liczników z bazy.
#[test]
fn v160_changed_spot_rules_refresh_the_badges_without_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    for (call, khz, mode, expected) in SPOTS {
        assert_eq!(badge(&mut app, call, khz, mode), expected, "{call}");
    }
    let loads = app.cluster.needed.loads();

    app.config.cluster_spots.need.confirmation = SpotConfirmation::Any;
    assert_eq!(badge(&mut app, "K2XX", 14_030.0, "CW"), Standard, "eQSL");
    app.config.cluster_spots.need.confirmation = SpotConfirmation::Lotw;
    assert_eq!(badge(&mut app, "DL5XX", 14_040.0, "CW"), Unconfirmed);
    app.config.cluster_spots.need = NeedRules::default();
    assert_eq!(badge(&mut app, "DL5XX", 14_040.0, "CW"), Standard);

    app.config.cluster_spots.need.show_new_band = false;
    assert_eq!(badge(&mut app, "DL2XX", 21_010.0, "CW"), NewSlot);
    app.config.cluster_spots.need = NeedRules::default();

    assert_eq!(badge(&mut app, "DL2XX", 5_355.0, "CW"), Standard, "60 m");
    app.config.cluster_spots.need.set_band("60m", true);
    assert_eq!(badge(&mut app, "DL2XX", 5_355.0, "CW"), NewBand, "60 m");
    app.config.cluster_spots.need = NeedRules::default();

    // Plan pasm operatora wyznacza emisję spotu bez emisji w komentarzu.
    assert_eq!(badge(&mut app, "DL5XX", 14_040.0, ""), Standard, "CW");
    let mut plan = app.config.active_bandplan().clone();
    for segment in &mut plan.band_mut("20m").unwrap().segments {
        segment.mode = crate::core::bandplan::SegmentMode::Ssb;
    }
    app.config.bandplan = Some(plan);
    assert_eq!(badge(&mut app, "DL5XX", 14_040.0, ""), NewSlot, "SSB");

    app.poll_log_pipeline();
    assert_eq!(app.cluster.needed.loads(), loads, "no reload");
}

/// Konfiguracja sprzed zmiany nie zmienia ustawień spotów i daje domyślne zasady oceny; własne
/// zasady przechodzą przez plik.
#[test]
fn v160_an_old_configuration_gets_the_default_spot_rules() {
    use crate::core::station::ClusterSpotSettings;
    let old: ClusterSpotSettings =
        serde_json::from_str(r#"{"max_age_minutes":30,"rbn_skimmer_spots":true}"#).unwrap();
    assert_eq!((old.max_age_minutes, old.rbn_skimmer_spots), (30, true));
    assert_eq!(old.need, NeedRules::default());
    let partial: ClusterSpotSettings =
        serde_json::from_str(r#"{"need":{"show_worked":false}}"#).unwrap();
    let expected = NeedRules {
        show_worked: false,
        ..NeedRules::default()
    };
    assert_eq!(partial.need, expected);

    let mut own = ClusterSpotSettings::default();
    own.need.confirmation = SpotConfirmation::Card;
    own.need.set_band("60m", true);
    let json = serde_json::to_string(&own).unwrap();
    assert_eq!(
        serde_json::from_str::<ClusterSpotSettings>(&json).unwrap(),
        own
    );
}

/// Tabela, panorama pasma, panorama SDR i filtr pokazują ten sam status tego samego spotu.
#[test]
fn v160_every_view_shows_the_same_status_of_a_spot() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    app.refresh_spot_statuses();
    let spots = app.cluster.spots.to_vec();
    assert_eq!(app.cluster.statuses.list.len(), spots.len());
    for ((spot, (call, .., expected)), rating) in spots
        .iter()
        .zip(SPOTS)
        .zip(app.cluster.statuses.list.clone())
    {
        assert_eq!(app.spot_rating(spot), rating, "{call}");
        assert_eq!(rating.mark(), SpotMark::Award(expected), "{call}");
        assert_eq!(app.cluster_spot_badge(spot), expected, "{call}");
    }
    assert_eq!(app.cluster.badge_cache.len(), spots.len(), "one cache");
}

/// Oceny całej listy są liczone po zmianie listy, liczników albo ustawień, a nie co klatkę.
#[test]
fn v160_the_statuses_are_computed_only_after_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    let rebuilds = |app: &mut SpLogApp| {
        for _ in 0..3 {
            app.refresh_spot_statuses();
        }
        app.cluster.statuses.rebuilds
    };
    assert_eq!(rebuilds(&mut app), 1);
    let limits = app.spot_limits();
    app.cluster
        .spots
        .ingest(s9_spot("JA9XX", 14_050.0, "CW"), limits);
    assert_eq!(rebuilds(&mut app), 2, "the list changed");
    app.config.cluster_spots.need.show_new_mode = false;
    assert_eq!(rebuilds(&mut app), 3, "the rules changed");
    app.handle_wsjtx_qso(QsoRecord {
        qso_date: "20260102".to_string(),
        time_on: "120000".to_string(),
        ..QsoRecord::new("JA1QQ", "20m", "CW")
    });
    app.poll_log_pipeline();
    assert_eq!(rebuilds(&mut app), 4, "the log changed");
    assert_eq!(rebuilds(&mut app), 4);
}

/// Oceny listy z cache są takie same, jak policzone od nowa z bieżącej migawki.
fn assert_statuses_are_fresh(app: &mut SpLogApp, context: &str) {
    app.refresh_spot_statuses();
    let spots = app.cluster.spots.to_vec();
    assert_eq!(app.cluster.statuses.list.len(), spots.len());
    for (spot, cached) in spots.iter().zip(&app.cluster.statuses.list) {
        let mode = app.spot_mode(spot);
        let mode = mode
            .as_ref()
            .map(crate::cluster::spot_info::SpotMode::log_mode);
        let fresh = app.assess_spot(&spot.dx_call, &spot.band, mode).rating;
        assert_eq!(*cached, fresh, "{context}: {}", spot.dx_call);
    }
}

/// Zapis QSO zmienia status tylko spotów tego samego kraju i tej samej stacji, więc tylko one
/// są oceniane od nowa.
#[test]
fn v160_a_logged_qso_assesses_only_the_spots_it_can_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    app.refresh_spot_statuses();
    let mut log = |call: &str, dxcc: u32| {
        let before = app.cluster.statuses.computed;
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.qso_date = "20260102".to_string();
        q.time_on = "120000".to_string();
        q.dxcc = Some(dxcc);
        q.journal_id = Some("DEFAULT".to_string());
        app.services
            .db
            .write_blocking(move |db| db.insert_qso(&q))
            .unwrap();
        assert!(app.settle_needed(SETTLE));
        assert_statuses_are_fresh(&mut app, call);
        app.cluster.statuses.computed - before
    };
    assert_eq!(log("JA1QQ", 339), 1, "one spot from Japan");
    // Dziennik może mieć inny kraj niż baza prefiksów: K2XX jest „zrobiona” mimo kraju 230.
    assert_eq!(log("K2XX", 230), 6, "five German spots and the station");
    assert_eq!(log("VK2AA", 150), 0, "no spot from Australia");
}

/// Nowe pliki krajów (podmiana reguł w działającym programie) od razu zmieniają oceny.
#[test]
fn v160_new_country_files_refresh_the_statuses() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    app.refresh_spot_statuses();
    app.services
        .prefix_matcher
        .replace_rules_from(PrefixMatcher::empty());
    assert_statuses_are_fresh(&mut app, "no country files");
    let known = app.cluster.statuses.list.iter();
    assert_eq!(known.filter(|r| r.assessment.reason.is_some()).count(), 0);
}

/// Po dowolnej serii zapisów, edycji, usunięć, wczytań i zmian zasad oceny z cache zgadzają się
/// z policzonymi od nowa.
#[test]
fn v160_cached_statuses_stay_equal_to_a_fresh_assessment() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    let calls = SPOTS.map(|(call, ..)| call);
    let mut seed = 7_u64;
    let mut below = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        ((seed >> 33) % n) as usize
    };
    let mut ids: Vec<i64> = Vec::new();
    for step in 0..60 {
        let mut q = QsoRecord::new(
            calls[below(7)],
            ["20m", "15m", "40m"][below(3)],
            ["CW", "SSB", "FT8"][below(3)],
        );
        q.qso_date = format!("202602{:02}", step % 28 + 1);
        q.time_on = format!("{:02}0000", step % 24);
        q.dxcc = Some([339, 230, 291, 0][below(4)]);
        q.lotw_qsl_rcvd = ["Y", "N"][below(2)].to_string();
        q.journal_id = Some("DEFAULT".to_string());
        let db = app.services.db.clone();
        match below(5) {
            0 | 1 if !ids.is_empty() => {
                let id = ids[below(ids.len() as u64)];
                db.write_blocking(move |db| db.update_qso(id, &q)).unwrap();
            }
            2 if !ids.is_empty() => {
                let id = ids.swap_remove(below(ids.len() as u64));
                db.write_blocking(move |db| db.delete_qso(id)).unwrap();
            }
            _ => ids.push(db.write_blocking(move |db| db.insert_qso(&q)).unwrap()),
        }
        if step % 13 == 5 {
            app.cluster.needed.request_reload();
        }
        if step % 17 == 9 {
            let rules = &mut app.config.cluster_spots.need;
            rules.show_worked = !rules.show_worked;
        }
        // Czasem kilka zmian przypada na jedno odświeżenie.
        if step % 3 != 0 {
            assert!(app.settle_needed(SETTLE));
            assert_statuses_are_fresh(&mut app, &format!("step {step}"));
        }
    }
}

/// Legenda zawiera symbol i pełną nazwę każdego oznaczenia, w każdym języku.
#[test]
fn v160_the_legend_lists_every_mark_with_its_name() {
    for lang in Language::ALL {
        let legend = crate::gui::spot_status::legend_text(false, lang);
        for kind in SpotBadgeKind::ALL {
            if kind == Standard {
                assert!(!legend.contains(kind.name(lang)), "{lang:?}: {legend}");
            } else {
                let entry = kind.label(lang);
                assert!(legend.contains(&entry), "{lang:?}: {legend}");
                assert!(legend.contains(kind.symbol()), "{lang:?}: {legend}");
            }
        }
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut |a, ui| {
            crate::gui::cluster_panel::render_spot_settings(
                ui,
                false,
                &mut a.config.cluster_spots,
                None,
                &a.gui.shortcuts.registry,
                a.gui.appearance.language,
            );
        });
        assert_eq!(s17g_text_rects(&shapes, &legend).len(), 1, "{lang:?}");
    }
}

fn reason(app: &mut SpLogApp, call: &str, khz: f64, mode: &str) -> Vec<String> {
    let spot = s9_spot(call, khz, mode);
    let rating = app.spot_rating(&spot);
    crate::gui::contest_spot_view::status_lines(app, &spot, rating)
}

/// Powód rozpisany na kraj, pasmo, emisję i slot; nieznane nigdy nie jest „brakiem”.
#[test]
fn v160_the_reason_spells_out_country_band_mode_and_slot() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let germany = "Fed. Rep. of Germany";
    let same_station = "This station is already in the log on this band and mode.";
    let cases: [(&str, f64, &str, &[&str]); 7] = [
        (
            "JA1XX",
            14_010.0,
            "CW",
            &[
                "⭐ new country (ATNO)",
                "Japan",
                "Country: missing",
                "Band 20m: missing",
                "Mode CW: missing",
                "Slot (band + mode): missing",
            ],
        ),
        (
            "DL4XX",
            7_010.0,
            "CW",
            &[
                "◊ new slot (band + mode)",
                germany,
                "Country: confirmed",
                "Band 40m: confirmed",
                "Mode CW: confirmed",
                "Slot (band + mode): missing",
            ],
        ),
        (
            "K1AA",
            14_030.0,
            "CW",
            &[
                "✓ worked",
                "United States",
                "Country: worked, not confirmed",
                "Band 20m: worked, not confirmed",
                "Mode CW: worked, not confirmed",
                "Slot (band + mode): worked, not confirmed",
                same_station,
            ],
        ),
        (
            "DL3XX",
            7_074.0,
            "FT8",
            &[
                "◆ new mode",
                germany,
                "Country: confirmed",
                "Band 40m: confirmed",
                "Mode digital: missing",
                "Slot (band + mode): missing",
            ],
        ),
        (
            "DL3XX",
            13_900.0,
            "SSB",
            &[
                "nothing new",
                germany,
                "Country: confirmed",
                "Band: unknown",
                "Mode phone: confirmed",
                "Slot (band + mode): unknown",
            ],
        ),
        (
            // Segment danych: emisja nieznana.
            "DL3XX",
            14_075.0,
            "",
            &[
                "nothing new",
                germany,
                "Country: confirmed",
                "Band 20m: confirmed",
                "Mode: unknown",
                "Slot (band + mode): unknown",
            ],
        ),
        (
            "DL3XX",
            5_355.0,
            "CW",
            &[
                "nothing new",
                germany,
                "Country: confirmed",
                "Band 60m: not counted as new (spot settings)",
                "Mode CW: confirmed",
                "Slot (band + mode): not counted as new (spot settings)",
            ],
        ),
    ];
    for (call, khz, mode, expected) in cases {
        assert_eq!(reason(&mut app, call, khz, mode), expected, "{call} {khz}");
    }
    assert_eq!(
        reason(&mut app, "0QQ", 14_010.0, "CW"),
        ["nothing new", "The country of this callsign is unknown."]
    );
    // Dziennik jeszcze się nie wczytał.
    app.cluster.needed.reset();
    assert_eq!(
        reason(&mut app, "JA1XX", 14_010.0, "CW"),
        [tr(key::CLUSTER_WHY_LOADING, Language::En)]
    );
}

fn cluster_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::cluster_panel::render_cluster_body(app, ui);
}

/// Najechanie na znak w tabeli pokazuje powód razem z danymi RBN.
#[test]
fn v160_the_callsign_tooltip_of_the_cluster_table_shows_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    v160_rbn_line(
        &mut app,
        "DX de DL0TST-#: 14025.1 JA1TST CW 12 dB 22 WPM CQ 1415Z",
    );
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let mut draw = cluster_view;
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    let hidden = ["Band 20m: missing", "Best SNR: 12 dB (DL0TST)"];
    for line in hidden {
        assert!(s17g_text_rects(&shapes, line).is_empty(), "{line}");
    }
    let pos = s17g_text_rects(&shapes, "JA1TST ⭐")[0].center();
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(pos)],
        &mut draw,
    );
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    for line in ["⭐ new country (ATNO)", "Japan"].iter().chain(&hidden) {
        assert_eq!(s17g_text_rects(&shapes, line).len(), 1, "{line}");
    }
}

/// Znaki spotów widoczne w tabeli klastra (bez symboli).
fn table_calls(app: &mut SpLogApp) -> (Vec<&'static str>, String) {
    let ctx = egui::Context::default();
    let mut draw = cluster_view;
    s17g_warm_up(&ctx, app, &mut draw);
    let texts = v141_frame_texts(&s17g_frame(&ctx, app, Vec::new(), &mut draw));
    let shown = SPOTS
        .iter()
        .map(|(call, ..)| *call)
        .filter(|call| texts.contains(call))
        .collect();
    (shown, texts)
}

fn hidden_text(count: usize) -> String {
    Msg::new(key::CLUSTER_FILTER_STATUS_HIDDEN)
        .arg("count", count)
        .text(Language::En)
}

/// Każda opcja filtra: widoczne spoty i liczba ukrytych (także przy zamkniętym panelu
/// filtrów); inne filtry nie zawyżają tej liczby.
#[test]
fn v160_the_status_filter_hides_spots_and_says_how_many() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    let own = StatusFilter::Custom(StatusSet::of(&[NewDxcc, Worked]));
    for (filter, expected) in [
        (
            StatusFilter::All,
            vec!["JA1XX", "DL2XX", "DL3XX", "DL4XX", "DL1AA", "K2XX", "DL5XX"],
        ),
        (
            StatusFilter::Needed,
            vec!["JA1XX", "DL2XX", "DL3XX", "DL4XX"],
        ),
        (
            StatusFilter::NeededOrUnconfirmed,
            vec!["JA1XX", "DL2XX", "DL3XX", "DL4XX", "K2XX"],
        ),
        (
            StatusFilter::HideWorked,
            vec!["JA1XX", "DL2XX", "DL3XX", "DL4XX", "K2XX", "DL5XX"],
        ),
        (own, vec!["JA1XX", "DL1AA"]),
        (StatusFilter::Custom(StatusSet::default()), vec![]),
    ] {
        for sidebar in [false, true] {
            app.cluster.show_filter_sidebar = sidebar;
            app.cluster.filter_status = filter.to_text();
            let (shown, texts) = table_calls(&mut app);
            assert_eq!(shown, expected, "{filter:?}");
            let hidden = SPOTS.len() - expected.len();
            assert_eq!(texts.contains(&hidden_text(hidden)), hidden > 0, "{texts}");
        }
    }
    // Pasmo 20 m: filtr statusu ukrywa z niego trzy spoty z pięciu.
    app.cluster.filter_status = StatusFilter::Needed.to_text();
    app.cluster.filter_band_selection = "20m".to_string();
    let (shown, texts) = table_calls(&mut app);
    assert_eq!(shown, ["JA1XX", "DL3XX"]);
    assert!(texts.contains(&hidden_text(3)), "{texts}");
}

/// Dopóki dziennik się nie wczyta, statusy są nieznane i filtr niczego nie ukrywa.
#[test]
fn v160_the_status_filter_hides_nothing_before_the_log_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    list_spots(&mut app);
    app.cluster.filter_status = StatusFilter::Needed.to_text();
    let (shown, texts) = table_calls(&mut app);
    assert_eq!(shown.len(), SPOTS.len());
    assert!(!texts.contains("status filter"), "{texts}");
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(table_calls(&mut app).0.len(), 4);
}

/// Wybór w panelu filtrów, własny zestaw, zapis stanu interfejsu i „Wyczyść filtry”.
#[test]
fn v160_the_status_filter_is_chosen_saved_and_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    list_spots(&mut app);
    app.cluster.show_filter_sidebar = true;
    let ctx = egui::Context::default();
    let mut draw = cluster_view;
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let filter = |app: &SpLogApp| StatusFilter::parse(&app.cluster.filter_status);
    s17g_click_text(&ctx, &mut app, "All", 0, &mut draw);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "Needed only", 0, &mut draw);
    assert_eq!(filter(&app), StatusFilter::Needed);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "Needed only", 0, &mut draw);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "Own selection", 0, &mut draw);
    let needed = [NewDxcc, NewBand, NewMode, NewSlot];
    assert_eq!(filter(&app), StatusFilter::Custom(StatusSet::of(&needed)));
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "✓ worked", 0, &mut draw);
    let own = StatusFilter::Custom(StatusSet::of(&[NewDxcc, NewBand, NewMode, NewSlot, Worked]));
    assert_eq!(filter(&app), own);

    let saved = app.ui_state_snapshot();
    let mut restarted = qso_form_test_app();
    restarted.apply_ui_state(&saved);
    assert_eq!(filter(&restarted), own);
    // Dotychczasowy zapis i pusty.
    for text in ["ALL", ""] {
        let mut old = saved.clone();
        old.cluster_status = text.to_string();
        restarted.apply_ui_state(&old);
        assert_eq!(filter(&restarted), StatusFilter::All);
    }

    s17g_warm_up(&ctx, &mut app, &mut draw);
    let clear = tr(key::CLUSTER_FILTER_CLEAR_BTN, Language::En);
    s17g_click_text(&ctx, &mut app, clear, 0, &mut draw);
    assert_eq!(filter(&app), StatusFilter::All);
}

/// Ustawienia oceny i filtr mają zlokalizowane nazwy `AccessKit` z pełnym tekstem statusu, a
/// klik zmienia ustawienie.
#[test]
fn v160_a11y_the_spot_rules_and_the_filter_are_named() {
    use egui::accesskit::Role;
    let view: V150View = |a, ui| {
        let lang = a.gui.appearance.language;
        crate::gui::cluster_panel::render_spot_settings(
            ui,
            false,
            &mut a.config.cluster_spots,
            None,
            &a.gui.shortcuts.registry,
            lang,
        );
    };
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, view);
        let boxes = tree.names_with_role(Role::CheckBox);
        for kind in [NewBand, NewMode, NewSlot, Unconfirmed, Worked] {
            let entry = kind.label(lang);
            assert!(boxes.contains(&entry), "{lang:?}: {boxes:?}");
        }
        let atno = NewDxcc.label(lang);
        assert!(!boxes.contains(&atno), "ATNO has no switch");
        for band in crate::core::bandplan::AMATEUR_BANDS {
            assert!(boxes.iter().any(|b| b == band.name), "{}", band.name);
        }
        let combo = crate::gui::a11y::clean_name(tr(key::CLUSTER_NEED_CONFIRMATION, lang));
        let combos = tree.names_with_role(Role::ComboBox);
        assert!(
            combos
                .iter()
                .any(|c| crate::gui::a11y::clean_name(c) == combo),
            "{lang:?}: {combos:?}"
        );
        let _ = v150_click(&ctx, &mut app, view, "60m");
        let _ = v150_click(&ctx, &mut app, view, &Worked.label(lang));
        let mut expected = NeedRules {
            show_worked: false,
            ..NeedRules::default()
        };
        expected.set_band("60m", true);
        assert_eq!(app.config.cluster_spots.need, expected, "{lang:?}");

        app.cluster.show_filter_sidebar = true;
        app.cluster.filter_status = "CUSTOM:new_dxcc".to_string();
        let tree = v150_settle(&egui::Context::default(), &mut app, cluster_view);
        let status = crate::gui::a11y::clean_name(tr(key::CLUSTER_FILTER_STATUS, lang));
        let combos = tree.names_with_role(Role::ComboBox);
        assert!(
            combos
                .iter()
                .any(|c| crate::gui::a11y::clean_name(c) == status),
            "{lang:?}: {combos:?}"
        );
        let boxes = tree.names_with_role(Role::CheckBox);
        for kind in SpotBadgeKind::ALL {
            let entry = kind.label(lang);
            assert!(boxes.contains(&entry), "{lang:?}: {boxes:?}");
        }
    }
}
