// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::entry_commands::{Desk, PLACES, Place};
use super::*;
use egui::{Event, Key, Modifiers};

fn own(qso: &QsoRecord) -> (Option<&str>, Option<&str>) {
    (qso.station_callsign.as_deref(), qso.operator.as_deref())
}

/// Ustalenie A w oknie programu: formularz, Mini HUD i okno zawodów zapisują znak stacji.
#[tokio::test]
async fn v160_5b_a_qso_typed_anywhere_has_the_station_call() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        desk.app.config.station.callsign = "SP6INA/P".to_string();
        desk.app.config.station.operator = "SP6INA".to_string();
        desk.type_text("DL1AAA");
        if place == Place::Contest {
            desk.key(Key::Tab, Modifiers::NONE);
            desk.type_text("599001");
        }
        desk.key(Key::Enter, Modifiers::NONE);
        let saved = desk.saved();
        assert_eq!(saved.len(), 1, "{place:?}");
        assert_eq!(own(&saved[0]), (Some("SP6INA/P"), Some("SP6INA")));
    }
}

/// QSO z innego programu w trakcie pisania nowego znaku dostaje znak sprzed zmiany.
#[tokio::test]
async fn v160_5b_a_half_typed_call_never_reaches_a_qso() {
    let mut desk = Desk::new(Place::Form).await;
    desk.app.poll_station();
    let (ctx, app) = (desk.ctx.clone(), &mut desk.app);
    let draw = |app: &mut SpLogApp, events: Vec<Event>| {
        crate::gui::a11y::audit::capture(&ctx, events, |ui| {
            app.poll_station();
            crate::gui::station_ledger::render_station_ledger_body(app, ui);
        });
    };
    let field = egui::Id::new("station_settings_input");
    draw(app, Vec::new());
    ctx.memory_mut(|m| m.request_focus(field));
    draw(app, Vec::new());
    draw(
        app,
        vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
    );
    draw(app, vec![Event::Text("SN6".to_string())]);
    assert_eq!(app.config.station.callsign, "SN6");
    app.handle_wsjtx_qso(QsoRecord::new("DL1AAA", "20m", "FT8"));
    draw(app, vec![Event::Text("A".to_string())]);
    ctx.memory_mut(|m| m.surrender_focus(field));
    draw(app, Vec::new());
    draw(app, Vec::new());
    app.handle_wsjtx_qso(QsoRecord::new("DL1BBB", "20m", "FT8"));
    let mut calls: Vec<_> = desk
        .saved()
        .into_iter()
        .map(|qso| (qso.callsign, qso.station_callsign.unwrap_or_default()))
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            ("DL1AAA".to_string(), "SP6INA".to_string()),
            ("DL1BBB".to_string(), "SN6A".to_string()),
        ]
    );
}
