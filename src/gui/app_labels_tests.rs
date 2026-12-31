// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Napisy, które mówią o właściwej rzeczy: nazwy języków, znak własnej stacji, kraj, adres
//! i port radia, nazwa pierwszego dziennika (`v1.6.0`, `6.1`).

use super::*;
use crate::core::cat_config::*;
use crate::core::database::journals::DEFAULT_JOURNAL_NAME;
use crate::core::i18n::{KEY_NAMES, Key, Language, key, tr};
use crate::core::ingest::adif_file::ImportMarker;
use crate::core::rig_id::RigId;
use crate::gui::text_fit::{SCREENS, cut_texts, each_text, settled, visible_texts};

type View = fn(&mut SpLogApp, &mut egui::Ui);

/// Tekst o podanej nazwie klucza z plików językowych.
fn named(name: &str, lang: Language) -> &'static str {
    let index = KEY_NAMES.iter().position(|known| *known == name);
    tr(
        Key::from_index(index.unwrap_or_else(|| panic!("no text {name}"))),
        lang,
    )
}

fn texts(app: &mut SpLogApp, view: View) -> Vec<String> {
    let screen = SCREENS[2];
    visible_texts(&settled(screen, |ui| view(app, ui)), screen)
}

fn wizard(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::welcome_wizard::render_welcome_wizard(app, ui.ctx());
}

fn cat_settings(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::cat_settings::render_cat_settings_window(app, ui.ctx());
}

/// W nagłówku kreatora język ma swoją nazwę, a wszystkie mieszczą się w dwóch wierszach.
#[test]
fn v160_6_1_the_wizard_names_every_language_in_at_most_two_rows() {
    let mut faults = Vec::new();
    for screen in SCREENS {
        for lang in Language::ALL {
            let mut app = qso_form_test_app();
            app.gui.appearance.language = lang;
            app.gui.chrome.show_welcome_wizard = true;
            let shapes = settled(screen, |ui| wizard(&mut app, ui));
            let mut rows = Vec::new();
            for language in Language::ALL {
                let mut place = None;
                each_text(&shapes, |text, _| {
                    if text.galley.text() == language.menu_name() {
                        place = Some(text.visual_bounding_rect().center().y);
                    }
                });
                match place {
                    // Litery z ogonkami i bez mają różną wysokość, wiersze dzieli więcej.
                    Some(y) if rows.iter().all(|row: &f32| (row - y).abs() > 8.0) => rows.push(y),
                    Some(_) => {}
                    None => faults.push(format!("{screen:?} {lang:?}: no {language:?}")),
                }
            }
            if rows.len() > 2 {
                faults.push(format!("{screen:?} {lang:?}: {} rows", rows.len()));
            }
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// Pole znaku własnej stacji nie nazywa się „Znak korespondenta”.
#[test]
fn v160_6_1_the_own_callsign_is_the_callsign_of_the_station() {
    let views: [(&str, View); 5] = [
        ("wizard", wizard),
        ("station profiles", |app, ui| {
            crate::gui::station_profiles::render_station_profiles_window(app, ui.ctx());
        }),
        ("station settings", |app, ui| {
            crate::gui::station_ledger::render_station_ledger_body(app, ui);
        }),
        ("cluster login", |app, ui| {
            crate::gui::cluster_panel::render_cluster_body(app, ui);
        }),
        ("journals", |app, ui| app.render_journal_manager(ui.ctx())),
    ];
    for (name, view) in views {
        for lang in Language::ALL {
            let mut app = qso_form_test_app();
            app.gui.appearance.language = lang;
            app.gui.chrome.show_welcome_wizard = true;
            app.gui.windows.show_station_profiles_window = true;
            let form = crate::gui::journal_manager::JournalForm::new();
            app.gui.dialogs.journal_dialog.is_open = true;
            app.gui.dialogs.journal_dialog.form = Some(form);
            let shown = texts(&mut app, view);
            let own = named("station.callsign", lang);
            assert!(
                shown.iter().any(|text| text.contains(own)),
                "{name} {lang:?}: no {own:?} in {shown:?}"
            );
            let other = format!("{}:", tr(key::QSO_CALLSIGN, lang));
            assert!(
                !shown
                    .iter()
                    .any(|text| text.trim_start_matches("(*) ") == other),
                "{name} {lang:?}: {other:?} at the own callsign"
            );
        }
    }
}

/// Lista stacji na mapie pasma to stacje usłyszane, a nie korespondenci.
#[test]
fn v160_6_1_spotted_stations_are_not_called_correspondents() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::Pl;
    let shown = texts(&mut app, |app, ui| {
        egui::CentralPanel::default().show(ui, |ui| app.render_tile_body("bandmap", ui));
    });
    assert!(shown.iter().any(|text| text == "Znak"), "{shown:?}");
    assert!(!shown.iter().any(|text| text == "Znak korespondenta"));
}

/// Przy polu z nazwą kraju stoi „Kraj DXCC”, a nie „Numer DXCC”.
#[test]
fn v160_6_1_the_country_field_is_not_called_a_number() {
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.gui.chrome.show_welcome_wizard = true;
        let shown = texts(&mut app, wizard);
        let has = |name| shown.contains(&format!("{}:", tr(name, lang)));
        assert!(has(key::GEO_COUNTRY), "{lang:?}: {shown:?}");
        assert!(!has(key::GEO_DXCC), "{lang:?}");
    }
}

/// Radia, które łączą się przez adres i port.
fn network_backends() -> Vec<(&'static str, RigBackendConfig)> {
    let host = || "192.168.100.200".to_string();
    vec![
        (
            "TCP",
            RigBackendConfig::Hamlib(HamlibBackendConfig::default()),
        ),
        (
            "FLRig",
            RigBackendConfig::Flrig(FlrigBackendConfig::default()),
        ),
        ("TCI", RigBackendConfig::Tci(TciBackendConfig::default())),
        (
            "KNS",
            RigBackendConfig::Kenwood(KenwoodConfig {
                transport: KenwoodTransportConfig::Lan {
                    host: host(),
                    port: 60000,
                },
                ..Default::default()
            }),
        ),
        (
            "K4",
            RigBackendConfig::Elecraft(ElecraftConfig {
                transport: ElecraftTransportConfig::Tcp {
                    host: host(),
                    port: 9200,
                },
                ..Default::default()
            }),
        ),
        (
            "FlexRadio",
            RigBackendConfig::FlexRadio(FlexRadioConfig {
                connection: FlexRadioConnectionConfig::Manual {
                    host: host(),
                    port: 4992,
                },
                ..Default::default()
            }),
        ),
    ]
}

/// Ustawienia CAT: adres i port każdego radia są w języku programu i mieszczą się w oknie.
#[test]
fn v160_6_1_the_address_of_every_radio_is_translated_and_fits() {
    let mut faults = Vec::new();
    for (name, backend) in network_backends() {
        let mut app = qso_form_test_app();
        app.gui.windows.show_cat_settings_window = true;
        let id = RigId::new("rig-1").unwrap();
        let connections = &mut app.cat.hamlib.connections;
        connections.insert(id.clone(), CatConnection::Tcp);
        app.config.cat_station = Some(CatStationConfig {
            rigs: vec![RigConfig {
                id: id.clone(),
                enabled: true,
                display_name: "Transceiver 1".into(),
                poll_interval_ms: 250,
                command_timeout_ms: 2000,
                backend,
            }],
            active_rx: Some(RigTargetConfig::rig_only(id)),
            ..Default::default()
        });
        for lang in Language::ALL {
            app.gui.appearance.language = lang;
            for screen in SCREENS {
                let shapes = settled(screen, |ui| cat_settings(&mut app, ui));
                for fault in cut_texts(&shapes, screen) {
                    faults.push(format!("{name} {lang:?} {screen:?}: {fault}"));
                }
                if screen != SCREENS[2] {
                    continue;
                }
                let shown = visible_texts(&shapes, screen);
                for label in ["net.host", "net.port"] {
                    // Obok adresu radia jest adres rotora.
                    let around: Vec<&str> = named(label, lang).split("{name}").collect();
                    let found = shown.iter().any(|text| {
                        text.starts_with(around[0])
                            && text.ends_with(around[1])
                            && text.contains(name)
                    });
                    if !found {
                        faults.push(format!("{name} {lang:?}: no {label} in {shown:?}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// Pierwszy dziennik nazywa się w języku programu w każdym oknie, a w bazie po staremu.
#[test]
fn v160_6_1_the_first_journal_is_named_in_the_language_of_the_program() {
    let views: [(&str, View); 4] = [
        ("bars", |app, ui| app.render_chrome_bars(ui)),
        ("journals", |app, ui| app.render_journal_manager(ui.ctx())),
        ("log check", |app, ui| app.render_log_check(ui.ctx())),
        ("import", |app, ui| app.render_adif_import(ui.ctx())),
    ];
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        assert_eq!(app.active_journal.name, DEFAULT_JOURNAL_NAME);
        app.open_journal_manager();
        app.open_log_check();
        app.runtime.adif_import.interrupted = Some(ImportMarker {
            source: "log.adi".into(),
            journal: DEFAULT_JOURNAL_NAME.into(),
            stored: 1,
            total: 2,
            ..Default::default()
        });
        let name = named("journal.default_name", lang);
        for (view_name, view) in views {
            let shown = texts(&mut app, view).join("\n");
            assert!(shown.contains(name), "{view_name} {lang:?}: {shown}");
            assert!(
                lang == Language::Pl || !shown.contains(DEFAULT_JOURNAL_NAME),
                "{view_name} {lang:?}: {shown}"
            );
        }
        let stored = app
            .services
            .db
            .read_blocking(LogDatabase::get_active_journal);
        assert_eq!(stored.unwrap().name, DEFAULT_JOURNAL_NAME, "{lang:?}");
    }
}
