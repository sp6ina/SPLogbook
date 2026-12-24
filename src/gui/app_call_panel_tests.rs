// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Podpowiedzi stacji i panel „zrobione” w polu znaku (`v1.6.0`, Bramka `#2`).

use super::entry_commands::{Desk, PLACES, Place};
use super::*;
use crate::core::call_suggestions::{Fit, Source};
use crate::core::i18n::{Key as TextKey, Language, Msg, key, tr};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::drill_filter::DrillFilter;
use crate::gui::state::ToastSeverity;
use egui::{Key, Modifiers};

fn log_qso(desk: &mut Desk, call: &str, band: &str, mode: &str, date: &str, lotw: &str) {
    let mut qso = QsoRecord::new(call, band, mode);
    qso.qso_date = date.to_string();
    qso.time_on = "1200".to_string();
    qso.lotw_qsl_rcvd = lotw.to_string();
    qso.journal_id = Some(desk.app.active_journal.id.clone());
    let ingestor = &desk.app.services.ingestor;
    let outcome = ingestor.ingest(qso, QsoOrigin::LanPeer).unwrap();
    desk.app.apply_stored_qso(&outcome.qso);
    let _ = desk.app.settle_log(SETTLE);
    assert!(desk.app.settle_needed(SETTLE));
}

fn spot(desk: &mut Desk, call: &str, khz: f64, age_secs: i64) {
    let line = format!("DX de SP1ABC:  {khz:.1}  {call}  CW  1200Z");
    let mut spot = crate::cluster::telnet::parse_dx_spot(&line).expect(&line);
    spot.received_at = jiff::Timestamp::now().as_second() - age_secs;
    let mut spots = desk.app.cluster.spots.to_vec();
    spots.push(spot);
    desk.app.cluster.spots.replace_all(spots);
}

fn known(desk: &Desk, calls: &[&str]) {
    let mut scp = desk.app.services.scp_engine.lock().unwrap();
    for call in calls {
        scp.insert(call);
    }
}

fn listed(desk: &Desk) -> Vec<(&str, Fit, Source)> {
    let suggestions = desk.app.entry.suggestions.iter();
    suggestions
        .map(|s| (s.call.as_str(), s.fit, s.sources[0]))
        .collect()
}

#[tokio::test]
async fn v160_2a_one_list_puts_the_likely_station_first() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "N");
    known(&desk, &["SP6AAA", "SP6SPT", "SP7LOG"]);
    let max_age = desk.app.config.cluster_spots.max_age_secs();
    spot(&mut desk, "SP6SPT", 14025.0, 0);
    spot(&mut desk, "SP6OFF", 7025.0, 0);
    spot(&mut desk, "SP6OLD", 14026.0, max_age + 60);
    let tree = desk.type_text("sp6");
    assert_eq!(
        listed(&desk),
        [
            ("SP6SPT", Fit::Start, Source::Spot),
            ("SP6LOG", Fit::Start, Source::OwnLog),
            ("SP6AAA", Fit::Start, Source::MasterScp),
        ]
    );
    // Powód jest w nazwie przycisku, więc słyszy go też czytnik ekranu.
    let reason = Msg::new(key::SUGGEST_FROM_SPOT).arg("band", "20m");
    let reason = reason.text(Language::Pl);
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    let best = names.iter().find(|n| n.starts_with("SP6SPT")).unwrap();
    assert!(best.contains(&reason) && best.contains("Ctrl+G"), "{best}");
    // Zmiana pasma: liczą się spoty z nowego.
    desk.app.entry.band = "40m".to_string();
    desk.frame(Vec::new());
    assert_eq!(listed(&desk)[0], ("SP6OFF", Fit::Start, Source::Spot));
    assert!(
        !listed(&desk)
            .iter()
            .any(|s| s.0 == "SP6SPT" && s.2 == Source::Spot)
    );
    desk.app.entry.band = "20m".to_string();
    desk.frame(Vec::new());
    spot(&mut desk, "SP6LOZ", 14030.0, 0);
    // Poprawki po pasujących, z tą samą kolejnością źródeł.
    desk.type_text("LOX");
    assert_eq!(
        listed(&desk),
        [
            ("SP6LOZ", Fit::Near(1), Source::Spot),
            ("SP6LOG", Fit::Near(1), Source::OwnLog),
            ("SP7LOG", Fit::Near(2), Source::MasterScp),
        ]
    );
}

#[tokio::test]
async fn v160_2a_ctrl_g_inserts_the_best_suggestion_in_every_place() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        known(&desk, &["DL1ABC", "DL1ABCD"]);
        desk.type_text("DL1AB");
        desk.key(Key::G, Modifiers::COMMAND);
        assert_eq!(desk.app.entry.callsign, "DL1ABC", "{place:?}");
        assert!(desk.has_callsign_focus(), "{place:?}");
        // Ponownie: następna możliwość, a nie ten sam znak.
        desk.key(Key::G, Modifiers::COMMAND);
        assert_eq!(desk.app.entry.callsign, "DL1ABCD", "{place:?}");
        // Bez podpowiedzi nic się nie zmienia.
        desk.app.entry.clear();
        desk.focus_callsign();
        desk.type_text("ZZ9ZZZ");
        desk.key(Key::G, Modifiers::COMMAND);
        assert_eq!(desk.app.entry.callsign, "ZZ9ZZZ", "{place:?}");
        let _ = desk.sent_without_transmitting().await;
    }
}

#[tokio::test]
async fn v160_2a_a_question_mark_searches_and_is_never_saved() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        known(&desk, &["SP6INA", "SP9INA", "SP6INB"]);
        desk.type_text("SP?INA");
        let calls: Vec<&str> = listed(&desk).iter().map(|s| s.0).collect();
        assert_eq!(calls, ["SP6INA", "SP9INA"], "{place:?}");
        assert!(desk.app.entry.lookup.debounce_until.is_none(), "{place:?}");
        if place == Place::Contest {
            desk.app.entry.exchange = "599 1".to_string();
        }
        desk.key(Key::Enter, Modifiers::NONE);
        assert_eq!(desk.saved().len(), 0, "{place:?}");
        let refusal = tr(key::SUGGEST_NOT_A_CALL, Language::Pl).replace("{text}", "SP?INA");
        assert_eq!(
            desk.last_toast(),
            (ToastSeverity::Error, refusal),
            "{place:?}"
        );
        assert_eq!(desk.app.entry.callsign, "SP?INA", "{place:?}");
    }
}

/// Kliknięcie podpowiedzi działa jak wpisanie znaku i nie zabiera fokusu.
#[tokio::test]
async fn v160_2a_a_clicked_suggestion_fills_the_callsign() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "N");
    let tree = desk.type_text("SP6");
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    let name = names.iter().find(|n| n.starts_with("SP6LOG")).unwrap();
    desk.frame(tree.click_events(name));
    desk.frame(Vec::new());
    assert_eq!(desk.app.entry.callsign, "SP6LOG");
    assert_eq!(desk.app.entry.past_qsos_for_active_call.len(), 1);
    assert!(desk.has_callsign_focus());
}

fn cell_name(who: &str, band: &str, class: &str, status: TextKey) -> String {
    format!("{who} · {band} · {class}: {}", tr(status, Language::Pl))
}

fn button(tree: &A11yTree, start: &str) -> String {
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    let found = names.iter().find(|name| name.starts_with(start));
    found
        .unwrap_or_else(|| panic!("{start}: {names:?}"))
        .clone()
}

#[tokio::test]
async fn v160_2a_the_worked_panel_shows_the_station_and_the_country() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "Y");
    log_qso(&mut desk, "SP6LOG", "20m", "USB", "20260301", "N");
    log_qso(&mut desk, "SP1XYZ", "20m", "FT8", "20260101", "N");
    desk.type_text("SP6LOG");
    let country = desk.app.entry.active_prefix_info.clone().unwrap();
    let tree = desk.frame(Vec::new());
    for (who, band, class, status) in [
        ("SP6LOG", "40m", "CW", key::WORKED_GRID_CONFIRMED),
        ("SP6LOG", "20m", "fonia", key::WORKED_GRID_WORKED),
        ("SP6LOG", "20m", "CW", key::WORKED_GRID_NEEDED),
        ("SP6LOG", "20m", "cyfrowa", key::WORKED_GRID_NEEDED),
        (&country.country, "40m", "CW", key::WORKED_GRID_CONFIRMED),
        (&country.country, "20m", "cyfrowa", key::WORKED_GRID_WORKED),
        (&country.country, "15m", "CW", key::WORKED_GRID_NEEDED),
    ] {
        button(&tree, &cell_name(who, band, class, status));
    }
    let name = button(&tree, "SP6LOG · 20m · fonia");
    assert!(name.contains("2026-03-01"), "{name}");
    let current = button(&tree, "SP6LOG · 20m · CW");
    assert!(current.contains(tr(key::WORKED_GRID_CURRENT, Language::Pl)));

    // Klatka bez zmian niczego nie liczy od nowa.
    let before = desk.app.entry.worked.key.clone();
    desk.app.entry.worked.grid.last = None;
    desk.frame(Vec::new());
    assert_eq!(desk.app.entry.worked.key, before);
    assert_eq!(desk.app.entry.worked.grid.last, None);
    // Zapisane QSO z tym krajem zmienia siatkę od razu.
    log_qso(&mut desk, "SP2NEW", "15m", "CW", "20260401", "N");
    let tree = desk.frame(Vec::new());
    let worked = key::WORKED_GRID_WORKED;
    button(&tree, &cell_name(&country.country, "15m", "CW", worked));
}

/// Nieznany kraj nie zostaje po poprzedniej stacji i nie udaje kraju niezrobionego.
#[tokio::test]
async fn v160_2a_an_unknown_country_is_not_shown_as_not_worked() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "Y");
    desk.type_text("SP6LOG");
    assert!(desk.app.entry.active_prefix_info.is_some());
    desk.app.entry.callsign = "QQ1ABC".to_string();
    desk.app.on_callsign_changed();
    assert!(desk.app.entry.active_prefix_info.is_none());
    assert!(desk.app.entry.active_award_status.is_none());
    assert_eq!(desk.app.entry.active_distance_km, 0.0);
    let tree = desk.frame(Vec::new());
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    let cells: Vec<_> = names
        .iter()
        .filter(|name| name.contains(" · 40m · "))
        .collect();
    assert_eq!(cells.len(), 3, "{cells:?}");
    assert!(cells.iter().all(|name| name.starts_with("QQ1ABC")));
    let country = tr(key::WORKED_GRID_COUNTRY, Language::Pl);
    assert!(!tree.label_texts().iter().any(|text| text == country));
}

/// Przed wczytaniem dziennika panel nie twierdzi, że stacji nie zrobiono, a potem pokazuje jej
/// QSO bez ponownego wpisywania znaku.
#[tokio::test]
async fn v160_2a_the_worked_panel_waits_for_the_log() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "Y");
    let index = desk.app.log.index.take();
    assert!(index.is_some());
    let tree = desk.type_text("SP6LOG");
    assert_eq!(desk.app.entry.past_qsos_for_active_call.len(), 0);
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    assert!(!names.iter().any(|name| name.starts_with("SP6LOG · ")));
    desk.app.log.index = index;
    desk.app.log.index_stamp += 1;
    desk.app.poll_log_pipeline();
    let tree = desk.frame(Vec::new());
    let confirmed = key::WORKED_GRID_CONFIRMED;
    button(&tree, &cell_name("SP6LOG", "40m", "CW", confirmed));
    // QSO z tą stacją zapisane na innym stanowisku.
    log_qso(&mut desk, "SP6LOG", "15m", "SSB", "20260501", "N");
    let tree = desk.frame(Vec::new());
    let worked = key::WORKED_GRID_WORKED;
    button(&tree, &cell_name("SP6LOG", "15m", "fonia", worked));
}

/// Kliknięcie komórki pokazuje dokładnie jej QSO filtrem dziennika.
#[tokio::test]
async fn v160_2a_a_cell_shows_its_qsos_in_the_log() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "20m", "CW", "20250101", "N");
    log_qso(&mut desk, "SP6LOG", "20m", "SSB", "20250102", "N");
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250103", "N");
    log_qso(&mut desk, "SP1XYZ", "20m", "CW", "20250104", "N");
    log_qso(&mut desk, "DL1ABC", "20m", "CW", "20250105", "N");
    desk.type_text("SP6LOG");
    let country = desk.app.entry.active_prefix_info.clone().unwrap().country;
    for (who, expected) in [
        ("SP6LOG", vec!["SP6LOG"]),
        (country.as_str(), vec!["SP1XYZ", "SP6LOG"]),
    ] {
        let tree = desk.frame(Vec::new());
        let name = button(&tree, &format!("{who} · 20m · CW"));
        desk.frame(tree.click_events(&name));
        let _ = desk.app.settle_log(SETTLE);
        let rows = desk.app.view_rows();
        let calls: Vec<&str> = rows.iter().map(|q| q.callsign.as_str()).collect();
        assert_eq!(calls, expected);
        let filter = desk.app.log_view.drill_filter.clone().unwrap();
        assert!(rows.iter().all(|q| filter.matches(q)));
        assert!(matches!(filter, DrillFilter::Worked(_)));
        assert!(
            filter
                .label(Language::Pl)
                .contains(&format!("{who} · 20m · CW"))
        );
    }
    // Pusta komórka niczego nie filtruje.
    desk.app.clear_drill_down();
    let tree = desk.frame(Vec::new());
    let name = button(&tree, "SP6LOG · 15m · CW");
    desk.frame(tree.click_events(&name));
    assert_eq!(desk.app.log_view.drill_filter, None);
}

/// `Tab` ma w siatce jeden przystanek, a strzałki przenoszą fokus między komórkami.
#[tokio::test]
async fn v160_2a_the_worked_panel_works_from_the_keyboard() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "SSB", "20250101", "N");
    desk.type_text("SP6LOG");
    let focused = |desk: &mut Desk| -> String {
        let tree = desk.frame(Vec::new());
        let id = desk.ctx.memory(egui::Memory::focused);
        id.map(|id| tree.name(id)).unwrap_or_default()
    };
    let mut stops = 0;
    for _ in 0..60 {
        desk.key(Key::Tab, Modifiers::NONE);
        let name = focused(&mut desk);
        stops += usize::from(name.contains(" · "));
        if name.contains(" · ") {
            assert!(name.starts_with("SP6LOG · 20m · CW"), "{name}");
            break;
        }
    }
    assert_eq!(stops, 1, "the grid is reached with Tab");
    // 20 m CW → 30 m → 40 m → fonia.
    for key in [Key::ArrowUp, Key::ArrowUp, Key::ArrowRight] {
        desk.key(key, Modifiers::NONE);
    }
    let name = focused(&mut desk);
    assert!(name.starts_with("SP6LOG · 40m · fonia"), "{name}");
    desk.key(Key::Space, Modifiers::NONE);
    assert!(desk.app.log_view.drill_filter.is_some());
    // Następny `Tab` wychodzi z siatki.
    desk.key(Key::Tab, Modifiers::NONE);
    let name = focused(&mut desk);
    assert!(!name.contains(" · "), "{name}");
}

/// W zawodach każde pasmo ma ten sam status, co spot tej stacji.
#[tokio::test]
async fn v160_2a_the_worked_panel_has_the_contest_status_of_every_band() {
    use crate::core::contest_spot::ContestNeed;
    let mut desk = Desk::new(Place::Contest).await;
    let app = &mut desk.app;
    let mut qso = QsoRecord::new("DL1ABC", "20m", "CW");
    app.tag_contest_qso(&mut qso);
    let now = jiff::Timestamp::now();
    qso.qso_date = now.strftime("%Y%m%d").to_string();
    qso.time_on = now.strftime("%H%M").to_string();
    qso.srx_string = Some("599 1".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    let outcome = app
        .services
        .ingestor
        .ingest(qso, QsoOrigin::Contest)
        .unwrap();
    app.apply_stored_qso(&outcome.qso);
    let _ = app.settle_log(SETTLE);
    assert!(app.settle_needed(SETTLE));
    desk.type_text("DL1ABC");
    desk.frame(Vec::new());
    let app = &desk.app;
    let grid = &app.entry.worked.grid;
    let bands: Vec<&str> = grid.rows.iter().map(|r| r.band.as_str()).collect();
    assert_eq!(bands, ["160m", "80m", "40m", "20m", "15m", "10m"]);
    for row in &grid.rows {
        let same_as_spot = app
            .assess_spot("DL1ABC", &row.band, Some("CW"))
            .rating
            .contest;
        assert_eq!(row.contest, same_as_spot, "{}", row.band);
        assert_eq!(row.contest == Some(ContestNeed::Dupe), row.band == "20m");
    }
}

/// Panel jest wąski: mieści się w najmniejszej szerokości formularza w każdym języku.
#[tokio::test]
async fn v160_2a_the_worked_panel_fits_a_narrow_column() {
    let mut desk = Desk::new(Place::Form).await;
    log_qso(&mut desk, "SP6LOG", "40m", "CW", "20250101", "Y");
    desk.type_text("SP6LOG");
    let grid = &desk.app.entry.worked.grid;
    assert!(grid.rows.iter().all(|row| row.country.is_some()));
    for lang in Language::ALL {
        desk.app.gui.appearance.language = lang;
        let app = &mut desk.app;
        let ctx = egui::Context::default();
        let mut width = 0.0;
        for _ in 0..3 {
            crate::gui::a11y::audit::capture(&ctx, Vec::new(), |ui| {
                ui.set_max_width(260.0);
                app.render_worked_panel(ui);
                width = ui.min_rect().width();
            });
        }
        assert!(width > 100.0 && width <= 261.0, "{lang:?}: {width}");
    }
}
