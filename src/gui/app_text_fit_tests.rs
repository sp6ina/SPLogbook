// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Teksty w każdym języku mieszczą się w oknach i paskach dodanych albo zmienionych w `1.6`:
//! żaden napis nie wychodzi poza okno i żaden nie jest skrócony wielokropkiem.

use super::*;
use crate::core::confirm_gaps::{Gap, GapKind, Routes};
use crate::core::confirm_sync::{ConfirmService, RemoteConfirmation};
use crate::core::database::confirm_match::CardRequest;
use crate::core::log_compare::{Comparison, Different, LocalQso};
use crate::core::upload_plan::{JournalId, UploadTarget};
use crate::gui::clublog_view::CardList;
use crate::gui::confirm_fetch_view::ConfirmResult;
use crate::gui::journal_manager::JournalForm;
use crate::gui::log_compare_view::CompareResult;
use crate::gui::online_sync_upload::FirstUpload;
use crate::gui::services_view::{GapRow, GapsList};
use crate::gui::state::fldigi::{FldigiFetch, FormField};
use crate::gui::state::history::{LargeQuestion, LargeStep, LogChange, PendingChange};
use crate::gui::state::log_grid::BulkEdit;
use crate::gui::state::manual_time::LiveAction;
use crate::gui::state::{SyncTab, Tile};
use crate::gui::text_fit::cut_in_every_language;

type Open = fn(&mut SpLogApp);
type Draw = fn(&mut SpLogApp, &mut egui::Ui);

/// Teksty, które program skraca celowo: dane operatora w wąskiej kolumnie, z pełną treścią
/// w dymku.
const USER_DATA: &[&str] = &[];

fn windows(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    app.render_advanced_module_windows(&ctx);
    app.render_dialogs(&ctx);
    app.render_chrome_overlays(&ctx);
}

fn sync_tab(app: &mut SpLogApp, tab: SyncTab) {
    app.online.show_online_sync_window = true;
    app.online.active_tab = tab;
}

fn journal(app: &SpLogApp) -> String {
    app.active_journal.id.clone()
}

fn asked(call: &str) -> RemoteConfirmation {
    RemoteConfirmation {
        callsign: call.into(),
        band: "20m".into(),
        mode: "CW".into(),
        qso_date: "20261201".into(),
        time_on: Some("1200".into()),
        ..Default::default()
    }
}

const QUESTIONS: &[(&str, Open)] = &[
    ("history", |a| a.log_view.history.window.open(None)),
    ("history conflict", |a| {
        a.log_view.history.conflict = Some(PendingChange {
            change: LogChange::Version {
                seq: 1,
                after: true,
            },
            conflicts: Vec::new(),
        });
    }),
    ("large deletion", |a| {
        a.log_view.history.large = Some(LargeQuestion {
            target: 1,
            step: LargeStep::Undo,
            reason: "database is locked".into(),
            rest: 1200,
        });
    }),
    ("bulk change", |a| {
        a.log_view.grid.bulk = Some(BulkEdit {
            ids: vec![1, 2, 3],
            field: crate::core::log_cells::CellField::Comment,
            text: String::new(),
            preview: None,
            pending: None,
            focus: true,
        });
    }),
    ("log check", |a| a.gui.dialogs.log_check.is_open = true),
    ("first upload", |a| {
        a.online.first_upload = Some(FirstUpload {
            target: UploadTarget::ClubLog,
            journal: JournalId::new(&a.active_journal.id).unwrap(),
            unsent: 1234,
            date: "20261201".into(),
        });
    }),
    ("card requests", |a| {
        let request = |call: &str, card: Option<&str>| CardRequest {
            asked: asked(call),
            qso_id: card.map(|_| 1),
            card: card.map(Into::into),
        };
        a.online.clublog.cards = Some(CardList {
            journal: journal(a),
            requests: vec![
                request("K1AA", Some("N")),
                request("K2BB", Some("Y")),
                request("K3CC", Some("I")),
                request("K4DD", None),
            ],
            partial: true,
        });
    }),
    ("confirmations", |a| {
        a.online.confirm.result = Some(ConfirmResult {
            service: ConfirmService::Lotw,
            journal: journal(a),
            done: None,
            pending: Vec::new(),
        });
    }),
    ("log comparison", |a| {
        let mut there = QsoRecord::new("K1AA", "20m", "CW");
        there.qso_date = "20261201".into();
        a.online.confirm.comparison = Some(CompareResult {
            journal: journal(a),
            comparison: Comparison {
                same: 1200,
                only_here: vec![LocalQso {
                    id: 1,
                    callsign: "K2BB".into(),
                    band: "40m".into(),
                    mode: "SSB".into(),
                    at: Some(1_766_700_000),
                }],
                only_there: vec![there],
                only_there_count: 1,
                different: vec![Different {
                    qso_id: 2,
                    callsign: "K3CC".into(),
                    here: "20m CW".into(),
                    there: "20m SSB".into(),
                }],
                different_count: 1,
                unreadable: 3,
                other_call: 4,
            },
            wavelog: None,
        });
    }),
    ("what to confirm", |a| {
        a.online.services.gaps = Some(GapsList {
            journal: journal(a),
            rows: vec![GapRow {
                gap: Gap {
                    kind: GapKind::Country,
                    dxcc: 291,
                    band: "20m".into(),
                    candidates: vec![1],
                    total: 3,
                },
                qso: QsoRecord::new("K1AA", "20m", "CW"),
                routes: Routes {
                    lotw: Some("2026-12-01".into()),
                    eqsl_ag: true,
                    other_log: true,
                    manager: Some("W3HNK".into()),
                },
            }],
            left: 12,
        });
    }),
    ("fldigi questions", |a| {
        a.entry.callsign = "K1AA".into();
        a.digital.fldigi.fetch = Some(FldigiFetch {
            form_call: "K1AA".into(),
            questions: vec![(FormField::Call, "K2BB".into())],
            rest: Vec::new(),
        });
    }),
    ("live time", |a| {
        a.gui.dialogs.live_question = Some(LiveAction::Fldigi);
    }),
    ("live time again", |a| {
        a.gui.dialogs.live_question = Some(LiveAction::Again);
    }),
    ("interrupted import", |a| {
        a.runtime.adif_import.interrupted = Some(crate::core::ingest::adif_file::ImportMarker {
            source: "log.adi".into(),
            journal: "SP6INA".into(),
            stored: 1200,
            total: 5000,
            ..Default::default()
        });
    }),
    ("add cluster", |a| a.cluster.show_add_cluster_dialog = true),
];

const TOOLS: &[(&str, Open)] = &[
    ("spot alerts", |a| a.open_spot_alerts()),
    ("shortcut editor", |a| a.open_shortcut_editor()),
    ("calendar", |a| a.calendar.open = true),
    ("data sources", |a| a.feeds.window = true),
    ("antenna comparison", |a| a.hearing.compare.window = true),
    ("command palette", |a| {
        a.gui.chrome.show_command_palette = true;
    }),
    ("entry commands", |a| {
        a.gui.windows.show_entry_commands = true;
    }),
    ("entry fields", |a| a.gui.windows.show_entry_fields = true),
    ("TX state", |a| a.cat.tx_window.open()),
    ("CAT diagnostics", |a| {
        a.gui.dialogs.cat_diagnostics.is_open = true;
    }),
    ("CAT settings", |a| {
        a.gui.windows.show_cat_settings_window = true;
    }),
    ("CAT settings, tested radio", |a| {
        cat_settings_7a::tested_radio(a);
    }),
    ("CAT settings, removed radio", |a| {
        cat_settings_7a::tested_radio(a);
        let rigs = &a.config.cat_station.as_ref().unwrap().rigs;
        a.cat.selected_rig_idx = 1;
        a.cat.removing_rig = Some(rigs[1].id.clone());
    }),
];

const SETTINGS: &[(&str, Open)] = &[
    ("theme", |a| a.open_theme_customizer([10, 120, 200])),
    ("status bar", |a| {
        a.gui.windows.show_status_bar_settings = true;
    }),
    ("toolbar", |a| {
        a.gui.windows.show_quick_access_customizer = true;
    }),
    ("log columns", |a| a.gui.windows.show_column_settings = true),
    ("workspace profiles", |a| {
        a.gui.windows.show_workspace_profiles_window = true;
    }),
    ("station profiles", |a| {
        a.gui.windows.show_station_profiles_window = true;
    }),
    ("multi-op", |a| a.gui.windows.show_multi_op_window = true),
    ("journals", |a| {
        a.gui.dialogs.journal_dialog.is_open = true;
        a.gui.dialogs.journal_dialog.form = Some(JournalForm::edit(
            &a.active_journal.clone(),
            a.gui.appearance.language,
        ));
    }),
    ("CSV export", |a| a.gui.dialogs.csv_export_dialog.open()),
    ("advanced filter", |a| {
        a.gui.dialogs.advanced_filter_dialog.is_open = true;
    }),
    ("duplicates", |a| a.duplicates.show_window = true),
    ("duplicates, question", |a| {
        a.duplicates.show_window = true;
        a.duplicates.selected_ids = (0..5).collect();
        a.duplicates.confirm_delete = true;
    }),
    ("duplicates, large question", |a| {
        a.duplicates.show_window = true;
        a.duplicates.selected_ids = (0..5_000).collect();
        a.duplicates.confirm_delete = true;
    }),
    ("astronomy", |a| a.gui.dialogs.astronomy_dialog.open()),
    ("QSL designer", |a| {
        a.gui.dialogs.qsl_designer_dialog.is_open = true;
    }),
    ("voice keyer", |a| a.voice_keyer.show_window = true),
    ("send spot", |a| {
        a.gui.dialogs.send_spot_dialog.is_open = true;
    }),
    ("own contest", |a| a.contest.show_custom_editor = true),
    ("edited QSO", |a| {
        let mut qso = QsoRecord::new("K0TST", "20m", "CW");
        qso.wwff_ref = Some("KFF-0001".into());
        a.log_view.editing_qso = Some(qso);
    }),
    ("manual", |a| a.gui.chrome.show_user_manual = true),
    ("wake on LAN", |a| a.gui.dialogs.wol_dialog.open()),
    ("band plan", |a| a.open_bandplan_editor()),
    ("plugins", |a| a.plugins_ui.show_manager = true),
    ("plugin catalogue", |a| {
        a.marketplace.show_window = true;
        a.marketplace.catalog = crate::plugins::marketplace::bundled_catalog();
    }),
    ("CW terminal", |a| {
        a.gui.dialogs.cw_terminal_dialog.is_open = true;
    }),
];

const SERVICES: &[(&str, Open)] = &[
    ("services", |a| sync_tab(a, SyncTab::Services)),
    ("LoTW", |a| sync_tab(a, SyncTab::Lotw)),
    ("eQSL", |a| sync_tab(a, SyncTab::Eqsl)),
    ("Club Log", |a| sync_tab(a, SyncTab::Clublog)),
    ("QRZ and HamQTH", |a| sync_tab(a, SyncTab::QrzHamqth)),
    ("Wavelog", |a| {
        sync_tab(a, SyncTab::CloudlogHrdlog);
        a.config.cloudlog_url = "https://log.example.com".into();
        a.config.cloudlog_api_key = "x".into();
    }),
    ("FLDigi", |a| sync_tab(a, SyncTab::Fldigi)),
    ("JS8Call", |a| sync_tab(a, SyncTab::Js8Call)),
    ("PSK Reporter", |a| sync_tab(a, SyncTab::PskReporter)),
    ("N1MM", |a| sync_tab(a, SyncTab::N1mm)),
    ("databases", |a| sync_tab(a, SyncTab::Databases)),
    ("upload queue", |a| sync_tab(a, SyncTab::Queue)),
    ("service log", |a| sync_tab(a, SyncTab::Logs)),
];

/// Kafelek w obszarze roboczym: treść wyższą od kafelka się przewija, jak w programie.
fn tile(app: &mut SpLogApp, id: &str, ui: &mut egui::Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::both().show(ui, |ui| app.render_tile_body(id, ui));
    });
}

/// Kafelki na całym ekranie i paski programu.
const VIEWS: &[(&str, Draw)] = &[
    ("menu, toolbar and status bar", |a, ui| {
        a.render_chrome_bars(ui);
    }),
    ("missing country files", |a, ui| {
        a.render_reference_message(ui, key::REF_CF_BANNER_MISSING);
    }),
    ("damaged country files", |a, ui| {
        a.render_reference_message(ui, key::REF_CF_BANNER_FAILED);
    }),
    ("log", |a, ui| tile(a, "log", ui)),
    ("QSO form", |a, ui| tile(a, "qso", ui)),
    ("DX cluster", |a, ui| tile(a, "cluster", ui)),
    ("band map", |a, ui| tile(a, "bandmap", ui)),
    ("world map", |a, ui| tile(a, "world_map", ui)),
    ("propagation", |a, ui| tile(a, "solar", ui)),
    ("VFO", |a, ui| tile(a, "vfo", ui)),
    ("contest", |a, ui| tile(a, Tile::Contest.id(), ui)),
    ("WSJT-X", |a, ui| tile(a, Tile::Wsjtx.id(), ui)),
    ("JS8Call", |a, ui| tile(a, Tile::Js8Call.id(), ui)),
    ("assistant", |a, ui| tile(a, Tile::Assistant.id(), ui)),
    ("awards", |a, ui| tile(a, Tile::Awards.id(), ui)),
    ("station equipment", |a, ui| tile(a, Tile::Ledger.id(), ui)),
    ("satellites", |a, ui| tile(a, "satellites", ui)),
    ("panorama", |a, ui| tile(a, "waterfall", ui)),
    ("Mini HUD", |a, ui| {
        a.config.compact_hud_mode = true;
        a.config.hud_operating_bar = false;
        crate::gui::mini_hud::render_mini_hud_bar(a, ui);
    }),
    ("operating bar", |a, ui| {
        a.config.compact_hud_mode = true;
        a.config.hud_operating_bar = true;
        crate::gui::mini_hud::render_mini_hud_bar(a, ui);
    }),
];

fn faults_of(name: &str, open: Open, draw: Draw) -> Vec<String> {
    let mut app = qso_form_test_app();
    let mut shown = None;
    let mut faults = cut_in_every_language(name, |lang, ui| {
        app.gui.appearance.language = lang;
        // Każdy ekran i język zaczyna od świeżo otwartego okna.
        let now = (ui.ctx().content_rect().size(), lang);
        if shown != Some(now) {
            shown = Some(now);
            open(&mut app);
        }
        draw(&mut app, ui);
    });
    faults.retain(|fault| {
        !USER_DATA
            .iter()
            .any(|data| fault.ends_with(&format!("{data:?}")))
    });
    faults
}

fn check(cases: &[(&str, Open)]) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let faults: Vec<String> = cases
        .iter()
        .flat_map(|(name, open)| faults_of(name, *open, windows))
        .collect();
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

#[test]
fn v160_6_no_text_is_cut_in_questions_and_results() {
    check(QUESTIONS);
}

#[test]
fn v160_6_no_text_is_cut_in_tools() {
    check(TOOLS);
}

#[test]
fn v160_6_no_text_is_cut_in_settings_and_editors() {
    check(SETTINGS);
}

#[test]
fn v160_6_no_text_is_cut_in_service_tabs() {
    check(SERVICES);
}

#[test]
fn v160_6_no_text_is_cut_in_bars_and_tiles() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let faults: Vec<String> = VIEWS
        .iter()
        .flat_map(|(name, draw)| faults_of(name, |_| {}, *draw))
        .collect();
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// Nazwy kolumn dziennika mieszczą się w kolumnach także przed zmianą ich szerokości.
#[test]
fn v160_6_no_text_is_cut_in_the_log_with_contacts() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    app.reload_qsos();
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < 700 {
        app.poll_log_pipeline();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut faults = cut_in_every_language("log", |lang, ui| {
        app.gui.appearance.language = lang;
        app.poll_log_pipeline();
        tile(&mut app, "log", ui);
    });
    // Na węższych ekranach tabelę przewija się w bok, więc kolumna na skraju bywa widoczna w części.
    faults.retain(|fault| fault.contains("shortened") || fault.contains("1920x"));
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
    let screen = crate::gui::text_fit::SCREENS[2];
    let shapes = crate::gui::text_fit::settled(screen, |ui| tile(&mut app, "log", ui));
    let texts = crate::gui::text_fit::visible_texts(&shapes, screen);
    let rows = texts.iter().filter(|text| text.starts_with("DEFAULT"));
    assert_eq!(rows.count(), 5, "{texts:?}");
}

/// Wybrany rozdział w spisie treści ma inny kolor niż tło zaznaczenia.
#[test]
fn v160_6_the_chosen_manual_chapter_is_readable() {
    let mut app = qso_form_test_app();
    app.gui.chrome.show_user_manual = true;
    let mut fill = egui::Color32::TRANSPARENT;
    let shapes = crate::gui::text_fit::settled(crate::gui::text_fit::SCREENS[2], |ui| {
        fill = ui.visuals().selection.bg_fill;
        windows(&mut app, ui);
    });
    let mut colors = Vec::new();
    crate::gui::text_fit::each_text(&shapes, |text, _| {
        if text.galley.text().starts_with("1. ") && text.galley.text().len() < 40 {
            colors.push(text.galley.job.sections[0].format.color);
        }
    });
    assert!(colors.len() >= 2, "the list and the heading: {colors:?}");
    assert!(!colors[0].eq(&fill), "{colors:?} on {fill:?}");
}
