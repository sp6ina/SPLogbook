// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pola RDA, DOK i innego programu w oknach oraz wybór kolumn CSV (`v1.6.0`, `7B`).

use super::*;
use crate::core::csv_export::{CsvColumn, CsvDelimiter};
use crate::core::i18n::{Language, key, tr};
use crate::core::special_fields::{DOK_FIELD, extra, set_extra};
use crate::core::station::FieldVisibility;
use crate::gui::csv_export_dialog::{CsvExportRequest, CsvExportScope};

fn form_app() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

fn form_names(app: &mut SpLogApp) -> crate::gui::a11y::audit::A11yTree {
    let ctx = egui::Context::default();
    v150_a11y_tree(
        &ctx,
        app,
        Vec::new(),
        crate::gui::qso_entry::render_qso_entry_body,
    )
}

fn station(app: &mut SpLogApp, dxcc: u32) {
    let info = crate::core::prefix::PrefixInfo {
        callsign: "X1ABC".to_string(),
        country: "Test".to_string(),
        arrl_prefix: "X".to_string(),
        dxcc,
        cqz: 14,
        ituz: 28,
        continent: "EU".to_string(),
        latitude: 50.0,
        longitude: 10.0,
        wpx_prefix: "X1".to_string(),
        province: None,
        subdivision_code: None,
        location_precision: crate::core::prefix::LocationPrecision::default(),
    };
    app.entry.callsign = "X1ABC".to_string();
    app.entry.active_prefix_info = Some(info);
}

/// `U3`, `U4`: pole samo pokazuje się stacji z kraju programu, a „zawsze” i „nigdy” wygrywają.
#[test]
fn v160_7b_rda_and_dok_appear_for_their_countries() {
    let mut app = form_app();
    for (dxcc, rda, dok) in [
        (54, true, false),
        (15, true, false),
        (126, true, false),
        (61, true, false),
        (151, true, false),
        (230, false, true),
        (291, false, false),
    ] {
        station(&mut app, dxcc);
        let tree = form_names(&mut app);
        assert_eq!(
            tree.has_label(tr(key::QSO_RDA, Language::En)),
            rda,
            "{dxcc}"
        );
        assert_eq!(
            tree.has_label(tr(key::QSO_DOK, Language::En)),
            dok,
            "{dxcc}"
        );
    }
    app.config.entry_fields.dok = FieldVisibility::Always;
    app.config.entry_fields.rda = FieldVisibility::Never;
    station(&mut app, 54);
    let tree = form_names(&mut app);
    assert!(tree.has_label(tr(key::QSO_DOK, Language::En)));
    assert!(!tree.has_label(tr(key::QSO_RDA, Language::En)));
    // Wartość, która się zapisze, jest widoczna także w ukrytym polu.
    app.entry.programmes.rda = "MA-01".to_string();
    assert!(form_names(&mut app).has_label(tr(key::QSO_RDA, Language::En)));
}

#[test]
fn v160_7b_the_form_writes_the_new_fields_once() {
    let mut app = form_app();
    app.entry.callsign = "UA3ABC".to_string();
    app.entry.programmes.rda = "ma-01".to_string();
    app.entry.programmes.dok = "75darc".to_string();
    app.entry.programmes.sig = "POTA".to_string();
    app.entry.programmes.sig_info = "RU-0001".to_string();
    let q = app.draft_qso_from_entry();
    assert_eq!(q.cnty.as_deref(), Some("MA-01"));
    assert_eq!(extra(&q, DOK_FIELD), Some("75DARC"));
    assert_eq!(q.pota_ref.as_deref(), Some("RU-0001"));
    assert_eq!((q.sig, q.sig_info), (None, None));
    app.entry.clear();
    let q = app.draft_qso_from_entry();
    assert_eq!((q.cnty, q.extra_fields.len()), (None, 0));
}

/// Samo otwarcie i narysowanie edycji niczego w QSO nie zmienia.
#[test]
fn v160_7b_showing_the_new_fields_changes_no_qso() {
    let mut app = form_app();
    for (dxcc, county, dok) in [
        (54, "Moscow, no RDA", "a-1"),
        (291, "MA,Middlesex", ""),
        (230, "", "75darc"),
        (54, "", ""),
    ] {
        let mut q = QsoRecord::new("X1ABC", "20m", "CW");
        q.id = Some(1);
        q.dxcc = Some(dxcc);
        q.cnty = (!county.is_empty()).then(|| county.to_string());
        set_extra(&mut q, DOK_FIELD, dok);
        q.sig = Some("wca".to_string());
        app.log_view.editing_qso = Some(q.clone());
        app.log_view.editing_base = Some(q.clone());
        let ctx = egui::Context::default();
        for visibility in [
            FieldVisibility::Auto,
            FieldVisibility::Never,
            FieldVisibility::Always,
        ] {
            app.config.entry_fields.rda = visibility;
            app.config.entry_fields.dok = visibility;
            for _ in 0..2 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    crate::gui::logbook_table::render_edit_qso_dialog(&mut app, &ui.ctx().clone());
                });
                out.textures_delta.clear();
            }
        }
        assert_eq!(app.log_view.editing_qso.as_ref(), Some(&q));
    }
}

/// `G-13-MED-04`: skróty formularza działają w każdym jego polu.
#[test]
fn v160_7b_form_shortcuts_work_in_every_field_of_the_form() {
    let mut app = form_app();
    let ctx = egui::Context::default();
    app.entry.focus_callsign_requested = false;
    for id in [
        "qso_entry_callsign",
        "qso_entry_pota",
        "qso_entry_wwff",
        "qso_entry_sota",
        "qso_entry_my_pota",
        "qso_entry_my_wwff",
        "qso_entry_my_sota",
        "qso_entry_date",
        "qso_entry_time",
        "qso_entry_time_off",
        "qso_entry_freq",
        "qso_entry_my_locator",
        "qso_entry_my_antenna",
        "qso_entry_rda",
        "qso_entry_dok",
        "qso_entry_sig",
        "qso_entry_sig_info",
    ] {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
        let context = app.determine_active_focus_context(&ctx);
        assert_eq!(
            context,
            crate::gui::shortcuts::ActiveFocusContext::MainQsoEntry,
            "{id}"
        );
    }
}

/// `G-11-MED-02`: zakres „bieżący widok” ma też filtr zaawansowany; kolumny idą w wybranej
/// kolejności i program je pamięta.
#[test]
fn v160_7b_the_csv_of_the_view_uses_the_advanced_filter_and_the_chosen_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 0)]);
    app.services
        .db
        .write_blocking(|db| {
            for (call, band) in [("DL1ABC", "20m"), ("DL2ABC", "40m")] {
                let mut q = QsoRecord::new(call, band, "CW");
                q.qso_date = "20260105".to_string();
                q.time_on = "120000".to_string();
                q.journal_id = Some("DEFAULT".to_string());
                db.insert_qso(&q)?;
            }
            Ok(())
        })
        .unwrap();
    assert!(app.settle_log(SETTLE));
    let filter = crate::core::database::AdvancedQsoFilter {
        bands: vec!["40m".to_string()],
        ..Default::default()
    };
    assert_eq!(app.apply_advanced_filter(filter).unwrap(), 1);
    let path = dir.path().join("view.csv");
    let request = CsvExportRequest {
        scope: CsvExportScope::Filtered,
        columns: vec![CsvColumn::Band, CsvColumn::Callsign],
        dialect: CsvDelimiter::Comma.into(),
        include_header: false,
    };
    app.write_csv_export(&request, path.clone());
    let deadline = std::time::Instant::now() + SETTLE;
    while !path.exists() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "40m,DL2ABC\r\n");
    assert_eq!(app.config.csv_columns, ["band", "callsign"]);
}
