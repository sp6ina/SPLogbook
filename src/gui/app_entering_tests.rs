// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO wchodzące do dziennika przez okno programu (`v1.6.0`, `7B`).

use super::entry_commands::{Desk, Place};
use super::spot_status::status_app;
use super::*;
use crate::digital::wsjtx::WsjtxMessage;

/// Znak pisany w chwili odebrania pakietu nie trafia do QSO z innego programu — w tej samej
/// kolejności, w jakiej klatka programu odbiera zdarzenia.
#[tokio::test]
async fn v160_7b_a_half_typed_call_never_reaches_a_received_qso() {
    let mut desk = Desk::new(Place::Form).await;
    let (ctx, app) = (desk.ctx.clone(), &mut desk.app);
    app.poll_station();
    app.config.station.callsign = "SN6".to_string();
    app.gui.chrome.typing_station = true;
    let qso = QsoRecord::new("DL1AAA", "20m", "FT8");
    let id = "WSJT-X".to_string();
    let logged = WsjtxMessage::QsoLogged {
        id,
        qso: Box::new(qso),
        from: None,
    };
    assert!(app.digital.wsjtx_tx.send(logged).is_ok());
    app.poll_main_async_events(&ctx);
    let saved = desk.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].station_callsign.as_deref(), Some("SP6INA"));
}

/// Mini HUD pokazuje każdą niepustą wartość, która zapisze się w QSO, a której nie ma w nim gdzie
/// wpisać.
#[test]
fn v160_7b_the_mini_hud_shows_what_it_will_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let ctx = egui::Context::default();
    let lang = app.lang();
    app.config.compact_hud_mode = true;
    app.entry.callsign = "DL1AAA".to_string();
    app.entry.comment = "K3 100W".to_string();
    app.entry.iota = "EU-047".to_string();
    app.entry.state = "NI".to_string();
    app.entry.pga = "WR01".to_string();
    app.entry.qsl_manager = "DJ1XX".to_string();
    app.entry.name = "Hans".to_string();
    let hidden = [
        (key::QSO_COMMENT, "K3 100W"),
        (key::QSO_IOTA, "EU-047"),
        (key::QSO_STATE, "NI"),
        (key::QSO_PGA, "WR01"),
        (key::QSO_QSL_MANAGER_HINT, "DJ1XX"),
    ];
    for bar in [false, true] {
        app.config.hud_operating_bar = bar;
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_hud);
        let texts = tree.label_texts();
        for (name, value) in hidden {
            let shown = format!("{}: {value}", tr(name, lang));
            assert!(
                texts.iter().any(|t| t.contains(&shown)),
                "{bar} {shown}: {texts:?}"
            );
        }
        // Okno ma pole imienia, pasek go nie ma.
        let name = format!("{}: Hans", tr(key::QSO_NAME, lang));
        assert_eq!(texts.iter().any(|t| t.contains(&name)), bar, "{texts:?}");
    }
}

/// Pole bez kontrolki w Mini HUD nie dostaje wartości z poprzedniego QSO.
#[tokio::test]
async fn v160_7b_a_hidden_field_is_not_filled_from_the_previous_qso() {
    for (place, name) in [
        (Place::Form, "Hans"),
        (Place::Hud, "Hans"),
        (Place::HudBar, ""),
    ] {
        let mut desk = Desk::new(place).await;
        let mut last = QsoRecord::new("DL1AAA", "40m", "CW");
        last.journal_id = Some(desk.app.active_journal.id.clone());
        last.name = Some("Hans".to_string());
        last.pga_ref = Some("WR01".to_string());
        desk.app.ingest_qso(last, QsoOrigin::Form).unwrap();
        assert!(desk.app.settle_log(SETTLE));
        desk.app.entry.callsign = "DL1AAA".to_string();
        desk.app.on_callsign_changed();
        assert_eq!(desk.app.entry.name, name, "{place:?}");
        let pga = if place == Place::Form { "WR01" } else { "" };
        assert_eq!(desk.app.entry.pga, pga, "{place:?}");
    }
}

/// Wtyczka po zapisie czyta zapisane QSO i jego „nowy kraj”, a nie otwarty formularz.
#[test]
fn v160_7b_plugins_read_the_saved_qso() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("hook.rhai"),
        r#"fn on_qso_logged(call_sign, band, mode, freq, atno) {
            notify(call_sign + "|" + qso_field("callsign") + "|" + qso_field("pota_ref") + "|" + atno);
        }"#,
    )
    .unwrap();
    let mut app = s2_app();
    app.config.plugins_enabled = true;
    let host = &app.services.plugin_engine;
    host.set_enabled(true);
    host.load_dir(dir.path());
    assert!(host.wait_idle(std::time::Duration::from_secs(10)));

    // W formularzu stacja z zaliczonego już kraju i jej park.
    app.entry.callsign = "SP1ABC".to_string();
    app.entry.pota = "PL-0001".to_string();
    app.on_callsign_changed();
    let received = |call: &str, dxcc: u32, minute: &str| {
        let mut qso = QsoRecord::new(call, "20m", "FT8");
        qso.qso_date = "20260101".to_string();
        qso.time_on = format!("12{minute}00");
        qso.dxcc = Some(dxcc);
        qso.pota_ref = Some("US-0001".to_string());
        qso
    };
    app.handle_wsjtx_qso(received("K1ABC", 291, "00"));
    app.handle_wsjtx_qso(received("K2ABC", 291, "01"));
    assert!(
        app.services
            .plugin_engine
            .wait_idle(std::time::Duration::from_secs(10))
    );
    app.process_plugin_commands();
    let told: Vec<_> = app
        .gui
        .chrome
        .toasts
        .iter()
        .filter(|t| t.message.contains("|US-0001|") || t.message.contains("|PL-0001|"))
        .map(|t| t.message.clone())
        .collect();
    assert_eq!(
        told,
        ["K1ABC|K1ABC|US-0001|true", "K2ABC|K2ABC|US-0001|false"]
    );
}

/// Czwarta droga: to samo QSO z innego źródła (np. import) nie jest błędem zapisu.
#[test]
fn v160_7b_a_qso_already_in_the_log_is_not_a_save_error() {
    let mut app = s2_app();
    let mut qso = QsoRecord::new("K1ABC", "20m", "FT8");
    qso.qso_date = "20260101".to_string();
    qso.time_on = "120000".to_string();
    app.handle_wsjtx_qso(qso.clone());
    let before = app.gui.chrome.toasts.iter().count();
    app.handle_wsjtx_qso(qso);
    let new = app.gui.chrome.toasts.iter().skip(before);
    let severities: Vec<_> = new.map(|t| t.severity).collect();
    assert!(
        !severities.contains(&crate::gui::state::ToastSeverity::Error),
        "{severities:?}"
    );
    assert_eq!(rows(&mut app).len(), 1);
}
