// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Panorama pasma ze statusem spotów (`v1.6.0` #1, `1C.2`): kolory i symbole, wiek, filtr
//! statusu, podpowiedź i skok do potrzebnej stacji.

use super::spot_status::{SPOTS, list_spots, status_app, unloaded_app};
use super::*;
use crate::core::bandmap_view::{BandSource, BandmapConfig, BandmapPane};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::bandmap::pane_view;
use crate::gui::bandmap_spots::NEW_SPOT_SECS;
use crate::gui::state::SpotBadgeKind;
use crate::gui::theme::ThemeExt;

pub(super) fn bandmap_view(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::bandmap::render_bandmap_content(app, ui);
}

/// Program z jednym paskiem na 20 m i spotami [`SPOTS`].
pub(super) fn bandmap_app(dir: &std::path::Path) -> Box<SpLogApp> {
    let mut app = status_app(dir);
    pin_to_20m(&mut app);
    list_spots(&mut app);
    app
}

fn pin_to_20m(app: &mut SpLogApp) {
    app.cat.rig_state.frequency_hz = 14_025_000;
    app.config.bandmap = BandmapConfig {
        panes: vec![BandmapPane {
            source: BandSource::Fixed("20m".into()),
            ..BandmapPane::default()
        }],
        ..BandmapConfig::default()
    };
}

fn settled_frame(ctx: &egui::Context, app: &mut SpLogApp) -> Vec<egui::epaint::ClippedShape> {
    let mut draw = bandmap_view;
    s17g_warm_up(ctx, app, &mut draw);
    s17g_frame(ctx, app, Vec::new(), &mut draw)
}

/// Etykiety skali (10 pt): treść i kolor.
fn plot_labels(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Color32)> {
    let mut labels = Vec::new();
    for clipped in shapes {
        if let egui::Shape::Text(text) = &clipped.shape
            && let Some(section) = text.galley.job.sections.first()
            && section.format.font_id == egui::FontId::proportional(10.0)
        {
            labels.push((text.galley.text().to_string(), section.format.color));
        }
    }
    labels
}

/// Etykieta skali i wiersz listy mają symbol statusu z tabeli klastra, a etykieta jego kolor.
#[test]
fn v160_the_band_map_shows_the_status_of_each_spot() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    let ctx = egui::Context::default();
    let shapes = settled_frame(&ctx, &mut app);
    let labels = plot_labels(&shapes);
    let mut palette = None;
    let _ = ctx.run_ui(s17g_input(Vec::new()), |ui| palette = Some(ui.palette()));
    let palette = palette.unwrap();
    for (call, khz, _, kind) in SPOTS {
        let text = format!("{call}{}", kind.suffix());
        if !(14_000.0..14_350.0).contains(&khz) {
            assert!(labels.iter().all(|(label, _)| *label != text), "{text}");
            continue;
        }
        assert!(
            labels.contains(&(text.clone(), kind.color(&palette))),
            "{text}: {labels:?}"
        );
        let shown = s17g_text_rects(&shapes, &text).len();
        assert!(shown >= 2, "{text}: scale and list, found {shown}");
    }
    let legend = crate::gui::spot_status::legend_text(false, Language::En);
    assert_eq!(s17g_text_rects(&shapes, &legend).len(), 1);
}

/// Dwadzieścia zwykłych spotów na częstotliwości nowego kraju: `+N` chowa zwykłe.
#[test]
fn v160_a_new_country_is_never_hidden_under_the_overflow_marker() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    pin_to_20m(&mut app);
    let mut spots: Vec<_> = (0..20)
        .map(|n| s9_spot(&format!("DL5A{}", char::from(b'A' + n)), 14_010.0, "CW"))
        .collect();
    spots.push(s9_spot("JA1XX", 14_010.0, "CW"));
    app.cluster.spots.replace_all(spots);
    let labels = plot_labels(&settled_frame(&egui::Context::default(), &mut app));
    let texts: Vec<&str> = labels.iter().map(|(text, _)| text.as_str()).collect();
    assert!(texts.contains(&"JA1XX ⭐"), "{texts:?}");
    assert!(texts.contains(&"+19"), "{texts:?}");
}

/// Panorama używa filtra statusu listy klastra; przełącznik wyłącza go tylko na panoramie i
/// jest zapisywany.
#[test]
fn v160_the_band_map_follows_the_status_filter_unless_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    app.cluster.filter_status = "NEEDED".to_string();
    let calls = |app: &SpLogApp| -> Vec<String> {
        pane_view(app, &app.config.bandmap.panes[0])
            .spots
            .iter()
            .map(|n| app.cluster.spots[*n].dx_call.clone())
            .collect()
    };
    let hidden = Msg::new(key::CLUSTER_FILTER_STATUS_HIDDEN)
        .arg("count", 3)
        .text(Language::En);
    let ctx = egui::Context::default();
    let shapes = settled_frame(&ctx, &mut app);
    assert_eq!(calls(&app), ["JA1XX", "DL3XX"]);
    assert_eq!(s17g_text_rects(&shapes, &hidden).len(), 1);
    assert!(!v141_frame_texts(&shapes).contains("DL5XX"));

    let switch = tr(key::BANDMAP_USE_STATUS_FILTER, Language::En);
    let mut draw = bandmap_view;
    s17g_click_text(&ctx, &mut app, switch, 0, &mut draw);
    let shapes = settled_frame(&ctx, &mut app);
    assert_eq!(calls(&app), ["JA1XX", "DL1AA", "K2XX", "DL5XX", "DL3XX"]);
    assert_eq!(s17g_text_rects(&shapes, &hidden).len(), 0);
    assert_eq!(
        app.cluster.filter_status, "NEEDED",
        "the cluster list keeps it"
    );
    let saved = std::fs::read_to_string(&app.paths.config_file_path).unwrap();
    let saved: AppConfig = serde_json::from_str(&saved).unwrap();
    assert!(saved.bandmap.ignore_status_filter);

    s17g_click_text(&ctx, &mut app, switch, 0, &mut draw);
    let _ = settled_frame(&ctx, &mut app);
    assert_eq!(calls(&app).len(), 2, "switched on again");

    // Bez migawki dziennika filtr niczego nie ukrywa.
    app.cluster.needed.reset();
    let _ = settled_frame(&ctx, &mut app);
    assert_eq!(calls(&app).len(), 5);
}

/// Plik konfiguracji sprzed tego przełącznika używa filtra listy klastra.
#[test]
fn v160_an_old_band_map_configuration_uses_the_status_filter() {
    let config: BandmapConfig = serde_json::from_str(r#"{"panes":[]}"#).unwrap();
    assert!(!config.ignore_status_filter);
    let mut own: BandmapConfig =
        serde_json::from_str(r#"{"panes":[],"ignore_status_filter":true}"#).unwrap();
    own.normalize();
    assert!(own.ignore_status_filter, "kept when the panes are repaired");
}

/// Spot jest „nowy” przez trzy minuty: tekst na liście, pogrubiona etykieta i zaplanowane
/// odświeżenie dopiero na najbliższą zmianę.
#[test]
fn v160_a_new_spot_is_marked_and_the_next_repaint_is_planned() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    pin_to_20m(&mut app);
    let frame = |app: &mut SpLogApp, seconds_ago: i64| {
        let now = jiff::Timestamp::now().as_second();
        let mut spot = s9_spot("JA1XX", 14_010.0, "CW");
        spot.origin.first_seen = now - seconds_ago;
        spot.received_at = now;
        app.cluster.spots.replace_all(vec![spot]);
        let ctx = egui::Context::default();
        for _ in 0..4 {
            let _ = settled_frame(&ctx, app);
        }
        let mut output = ctx.run_ui(s17g_input(Vec::new()), |ui| bandmap_view(app, ui));
        output.textures_delta.clear();
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        let bold = plot_labels(&output.shapes)
            .iter()
            .filter(|(text, _)| text == "JA1XX ⭐")
            .count();
        let marked = v141_frame_texts(&output.shapes).contains(&format!(
            "1200 · {}",
            tr(key::BANDMAP_NEW_SPOT, Language::En)
        ));
        (bold, marked, delay.as_secs())
    };
    let (bold, marked, delay) = frame(&mut app, 60);
    assert_eq!((bold, marked), (2, true), "a bold label is drawn twice");
    assert!((110..=121).contains(&delay), "next change in {delay} s");
    let (bold, marked, delay) = frame(&mut app, NEW_SPOT_SECS + 5);
    assert_eq!((bold, marked), (1, false));
    let quarter = app.config.cluster_spots.max_age_secs() as u64 / 4;
    assert!(
        (quarter - 10..=quarter + 1).contains(&delay),
        "next change in {delay} s, expected {quarter}"
    );
}

/// Najechanie na etykietę skali pokazuje znak, częstotliwość, wiek, zgłaszającego i powód.
#[test]
fn v160_the_band_map_tooltip_explains_the_spot() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    pin_to_20m(&mut app);
    let mut spot = s9_spot("JA1XX", 14_010.0, "CW");
    spot.spotter = "OK1ABC".to_string();
    spot.received_at -= 5 * 60;
    spot.origin.first_seen = spot.received_at;
    app.cluster.spots.replace_all(vec![spot]);
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let shapes = settled_frame(&ctx, &mut app);
    let lines = [
        "JA1XX · 14010.0 kHz",
        "Last reported 5 min ago",
        "Spotter: OK1ABC",
        "⭐ new country (ATNO)",
        "Band 20m: missing",
    ];
    for line in lines {
        assert!(s17g_text_rects(&shapes, line).is_empty(), "{line}");
    }
    // Etykieta skali leży nad listą stacji.
    let rects = s17g_text_rects(&shapes, "JA1XX ⭐");
    for (place, rect) in [("scale", rects[0]), ("list", rects[1])] {
        let mut draw = bandmap_view;
        s17g_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(rect.center())],
            &mut draw,
        );
        let shapes = settled_frame(&ctx, &mut app);
        for line in lines {
            assert_eq!(s17g_text_rects(&shapes, line).len(), 1, "{place}: {line}");
        }
    }
}

pub(super) fn press_jump(ctx: &egui::Context, app: &mut SpLogApp, modifiers: egui::Modifiers) {
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        ui.add(egui::TextEdit::singleline(&mut app.entry.callsign).id(egui::Id::new("call")));
    };
    s17g_frame(ctx, app, s17g_key_tap(egui::Key::J, modifiers), &mut draw);
}

pub(super) const NEXT: egui::Modifiers = egui::Modifiers::COMMAND;

/// `Ctrl+J` i `Ctrl+Shift+J`: potrzebne stacje pasma VFO w obie strony, z zawijaniem, także
/// przy kursorze w polu znaku. Stacje zrobione i z innych pasm są pomijane.
#[tokio::test]
async fn v160_the_jump_visits_the_needed_stations_of_the_vfo_band() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    let previous = NEXT.plus(egui::Modifiers::SHIFT);
    let ctx = egui::Context::default();
    press_jump(&ctx, &mut app, egui::Modifiers::NONE);
    for (modifiers, call, hz) in [
        (NEXT, "DL3XX", 14_074_000),
        (NEXT, "JA1XX", 14_010_000),
        (previous, "DL3XX", 14_074_000),
        (previous, "JA1XX", 14_010_000),
    ] {
        press_jump(&ctx, &mut app, modifiers);
        assert_eq!(app.cat.rig_state.frequency_hz, hz, "{call}");
        assert_eq!(app.entry.callsign, call);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("call")));
    }
    // Inne modyfikatory i autorepeat nie stroją.
    let before = app.cat.rig_state.frequency_hz;
    press_jump(&ctx, &mut app, NEXT.plus(egui::Modifiers::ALT));
    assert_eq!(app.cat.rig_state.frequency_hz, before, "Ctrl+Alt+J");
    let mut held = Vec::new();
    for _ in 0..3 {
        s17g_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::J, NEXT)],
            &mut |app, ui| app.handle_input_and_shortcuts(ui.ctx()),
        );
        held.push(app.cat.rig_state.frequency_hz);
    }
    assert_eq!(held, [14_074_000; 3], "a held key tunes once");
    press_jump(&ctx, &mut app, egui::Modifiers::NONE);
    let before = app.cat.rig_state.frequency_hz;
    // Okno modalne blokuje skok.
    app.gui.dialogs.journal_dialog.is_open = true;
    press_jump(&ctx, &mut app, NEXT);
    assert_eq!(app.cat.rig_state.frequency_hz, before, "behind a dialog");
    app.gui.dialogs.journal_dialog.is_open = false;
    press_jump(&ctx, &mut app, NEXT);
    assert_ne!(app.cat.rig_state.frequency_hz, before);
}

/// Bez potrzebnej stacji i bez wczytanego dziennika skok tylko o tym mówi. Własny filtr, który
/// ukrywa stację, wyklucza ją też ze skoku.
#[tokio::test]
async fn v160_the_jump_without_a_target_leaves_the_radio_alone() {
    use crate::gui::bandmap_spots::JumpDirection::Next;
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    let expect_message = |app: &mut SpLogApp, message: &str| {
        let before = app.cat.rig_state.frequency_hz;
        app.jump_to_needed_spot(Next);
        assert_eq!(app.cat.rig_state.frequency_hz, before);
        assert_eq!(app.entry.callsign, "");
        let latest = app.gui.chrome.toasts.latest().map(|t| t.message.clone());
        assert_eq!(latest.as_deref(), Some(message));
    };
    app.cluster.filter_status = "CUSTOM:worked".to_string();
    expect_message(&mut app, "No needed station on 20m.");
    app.cluster.filter_status = "ALL".to_string();
    app.cat.rig_state.frequency_hz = 28_500_000;
    expect_message(&mut app, "No needed station on 10m.");

    let dir = tempfile::tempdir().unwrap();
    let mut app = unloaded_app(dir.path());
    pin_to_20m(&mut app);
    list_spots(&mut app);
    expect_message(&mut app, tr(key::CLUSTER_WHY_LOADING, Language::En));
}

/// Przyciski panoramy i paleta poleceń prowadzą tą samą drogą co skrót.
#[tokio::test]
async fn v160_the_jump_buttons_and_commands_tune_like_the_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    let ctx = egui::Context::default();
    let next = tr(key::SHORTCUTS_NEXT_NEEDED_SPOT, Language::En);
    let _ = v150_click(&ctx, &mut app, bandmap_view, next);
    assert_eq!(app.entry.callsign, "DL3XX");
    let previous = tr(key::SHORTCUTS_PREVIOUS_NEEDED_SPOT, Language::En);
    let _ = v150_click(&ctx, &mut app, bandmap_view, previous);
    assert_eq!(app.entry.callsign, "JA1XX");
    for (label, call) in [
        (key::SHORTCUTS_NEXT_NEEDED_SPOT, "DL3XX"),
        (key::SHORTCUTS_PREVIOUS_NEEDED_SPOT, "JA1XX"),
    ] {
        let command = crate::gui::command_palette::COMMANDS
            .iter()
            .find(|c| c.label_key == label)
            .expect("polecenie w palecie");
        (command.run)(&mut app);
        assert_eq!(app.entry.callsign, call);
    }
}

/// Czytnik ekranu dostaje liczbę spotów według statusu, a wiersze listy i przyciski `QSY`
/// pełną nazwę statusu, w każdym języku.
#[test]
fn v160_a11y_the_band_map_speaks_the_status() {
    use egui::accesskit::Role;
    let dir = tempfile::tempdir().unwrap();
    let mut app = bandmap_app(dir.path());
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let tree = v150_settle(&egui::Context::default(), &mut app, bandmap_view);
        v150_assert_named("band map", &tree);
        let canvas = tree.names_with_role(Role::Image).join("\n");
        for (kind, count) in [
            (SpotBadgeKind::NewDxcc, 1),
            (SpotBadgeKind::NewMode, 1),
            (SpotBadgeKind::Worked, 1),
        ] {
            let part = format!("{}: {count}", kind.name(lang));
            assert!(canvas.contains(&part), "{lang:?}: {part} in {canvas}");
        }
        assert!(
            !canvas.contains(SpotBadgeKind::NewBand.name(lang)),
            "{lang:?}: 15 m is not on this strip"
        );
        let atno = SpotBadgeKind::NewDxcc.name(lang);
        let buttons = tree.names_with_role(Role::Button);
        assert!(
            buttons.contains(&format!("QSY JA1XX, {atno}")),
            "{lang:?}: {buttons:?}"
        );
        let labels = tree.names_with_role(Role::Label);
        assert!(
            labels.contains(&format!("JA1XX, {atno}")),
            "{lang:?}: {labels:?}"
        );
    }
}

/// Lista stacji rysuje tylko widoczne wiersze, a oceny liczone są raz na zmianę listy.
#[test]
fn v160_a_long_station_list_draws_only_the_visible_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    pin_to_20m(&mut app);
    app.cluster.spots.replace_all(
        (0..2_000)
            .map(|n| s9_spot(&format!("DL{n}A"), 14_000.0 + f64::from(n) * 0.1, "CW"))
            .collect(),
    );
    let ctx = egui::Context::default();
    let tree = v150_settle(&ctx, &mut app, bandmap_view);
    let buttons = tree.names_with_role(egui::accesskit::Role::Button);
    let rows = buttons.iter().filter(|b| b.starts_with("QSY")).count();
    assert!((3..20).contains(&rows), "{rows} rows drawn");
    let rebuilds = app.cluster.statuses.rebuilds;
    let _ = settled_frame(&ctx, &mut app);
    assert_eq!(app.cluster.statuses.rebuilds, rebuilds);
}
