// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: okno ustawień CAT, filtr, rotor i częstotliwość, której program nie zna.

use super::*;
use crate::cat::backend::RigProbeResult;
use crate::cat::config::{
    CatStationConfig, FlrigConfig, HamlibConfig, KenwoodConfig, KenwoodTransportConfig,
    RigBackendConfig, RigConfig,
};
use crate::cat::rig::RigCapabilities;
use crate::cat::rotor::RotorState;
use crate::cat::test_support::{scripted_station, wait_for_entry};
use crate::core::cat_config::KnsLogin;
use crate::core::i18n::Language;
use crate::gui::a11y::audit::A11yTree;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn rig(id: &str, backend: RigBackendConfig) -> RigConfig {
    RigConfig {
        backend,
        ..pr20_tci_rig(id, 40001, true)
    }
}

fn hamlib(id: &str, model: &str, serial_port: &str) -> RigConfig {
    let config = HamlibConfig {
        rig_model: model.to_string(),
        serial_port: serial_port.to_string(),
        auto_start_rigctld: false,
        ..HamlibConfig::default()
    };
    rig(id, RigBackendConfig::Hamlib(config))
}

fn kenwood_lan(id: &str) -> RigConfig {
    let config = KenwoodConfig {
        transport: KenwoodTransportConfig::Lan {
            host: "127.0.0.1".to_string(),
            port: 60000,
        },
        model: "TS-890S".to_string(),
    };
    rig(id, RigBackendConfig::Kenwood(config))
}

fn login(password: &str) -> KnsLogin {
    KnsLogin {
        account: "konto7A".to_string(),
        password: password.to_string(),
    }
}

/// Otwarte okno ustawień CAT z podanymi radiami, zapisanymi też w pliku.
struct Window {
    app: SpLogApp,
    ctx: egui::Context,
    runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Window {
    fn open(rigs: Vec<RigConfig>) -> Self {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut app = pr20_app(rigs);
        app.gui.appearance.language = Language::En;
        app.paths.config_file_path = dir.path().join("station_config.json");
        app.gui.windows.show_cat_settings_window = false;
        {
            let _guard = runtime.enter();
            app.save_station_config();
        }
        app.gui.windows.show_cat_settings_window = true;
        Self {
            app,
            ctx: egui::Context::default(),
            runtime,
            _dir: dir,
        }
    }

    fn see(&mut self) -> A11yTree {
        let _guard = self.runtime.enter();
        v150_settle(&self.ctx, &mut self.app, pr20_draw)
    }

    fn click(&mut self, name: &str) -> A11yTree {
        let _guard = self.runtime.enter();
        v150_click(&self.ctx, &mut self.app, pr20_draw, name)
    }

    fn events(&mut self, events: Vec<egui::Event>) {
        let _guard = self.runtime.enter();
        v150_a11y_tree(&self.ctx, &mut self.app, events, pr20_draw);
    }

    fn rigs(&self) -> Vec<String> {
        let station = self.app.config.cat_station.as_ref().unwrap();
        station.rigs.iter().map(|rig| rig.id.to_string()).collect()
    }

    /// Radia z pliku ustawień, czyli to, co zostałoby po awarii programu.
    fn rigs_in_file(&self) -> Vec<String> {
        let text = std::fs::read_to_string(&self.app.paths.config_file_path).unwrap();
        let file: serde_json::Value = serde_json::from_str(&text).unwrap();
        let rigs = file["cat_station"]["rigs"].as_array();
        let id = |rig: &serde_json::Value| rig["id"].as_str().unwrap_or_default().to_string();
        rigs.map(|rigs| rigs.iter().map(id).collect())
            .unwrap_or_default()
    }
}

fn texts(tree: &A11yTree) -> String {
    tree.label_texts().join("\n")
}

/// Kosz pyta i mówi o haśle. „Zostaw” zostawia wszystko, dopiero „Usuń radio” usuwa.
#[test]
fn v160_7a_removing_a_radio_asks_first_and_names_the_password() {
    let mut window = Window::open(vec![pr20_tci_rig("tci", 40001, true), kenwood_lan("kns")]);
    let id = crate::cat::RigId::new("kns").unwrap();
    let logins = &mut window.app.config.kenwood_lan_logins;
    logins.insert(id.clone(), login("haslo7Ab"));
    window.app.cat.selected_rig_idx = 1;

    let tree = window.click("Delete");
    assert_eq!(window.rigs(), ["tci", "kns"], "one click removes nothing");
    let question = texts(&tree);
    assert!(question.contains("Remove the radio “kns”?"), "{question}");
    assert!(question.contains("its password"), "{question}");
    let tree = window.click("Keep the radio");
    assert_eq!(window.rigs(), ["tci", "kns"]);
    assert!(window.app.config.kenwood_lan_logins.contains_key(&id));
    assert!(!texts(&tree).contains("Remove the radio"));

    window.click("Delete");
    window.click("Remove the radio");
    assert_eq!(window.rigs(), ["tci"]);
    assert!(window.app.config.kenwood_lan_logins.is_empty());

    // Radio bez konta sieciowego: pytanie nie mówi o haśle.
    let plain = vec![
        pr20_tci_rig("a", 40001, true),
        pr20_tci_rig("b", 40002, true),
    ];
    let mut window = Window::open(plain);
    window.app.cat.selected_rig_idx = 1;
    let question = texts(&window.click("Delete"));
    assert!(question.contains("Remove the radio “b”?"), "{question}");
    assert!(!question.contains("password"), "{question}");
}

/// Zapis w czasie rysowania okna zostawia w pliku oba radia.
#[test]
fn v160_7a_saving_while_the_window_is_drawn_keeps_the_radios() {
    let rigs = vec![
        pr20_tci_rig("a", 40001, true),
        pr20_tci_rig("b", 40002, true),
    ];
    let mut window = Window::open(rigs);
    window.app.config.cat_sharing_port = v160_closed_port().max(1024);
    let share = tr(key::CAT_SETTINGS_SHARING_ENABLE, Language::En);
    window.click(share);
    assert!(window.app.config.cat_sharing_enabled);
    assert_eq!(window.rigs_in_file(), ["a", "b"]);
    assert_eq!(window.rigs(), ["a", "b"]);
}

/// „Zamknij”, krzyżyk i `Esc` nie zapisują ustawień, których „Zapisz” nie przyjęło, i mówią
/// o tym. Poprawne zmiany zostają jak dotąd.
#[test]
fn v160_7a_closing_never_stores_faulty_settings() {
    for by_key in [false, true] {
        let mut window = Window::open(vec![kenwood_lan("kns")]);
        let id = window.app.config.cat_station.as_ref().unwrap().rigs[0]
            .id
            .clone();
        window.see();
        let logins = &mut window.app.config.kenwood_lan_logins;
        logins.insert(id.clone(), login(""));
        window.click(tr(key::BTN_SAVE, Language::En));
        assert!(window.app.gui.windows.show_cat_settings_window, "refused");
        window.app.save_station_config();
        assert!(
            window.app.config.kenwood_lan_logins.contains_key(&id),
            "another save does not disturb the editing"
        );
        if by_key {
            window.app.gui.windows.show_cat_settings_window = false;
            window.see();
        } else {
            window.click("Close");
        }
        assert!(!window.app.gui.windows.show_cat_settings_window);
        assert!(window.app.config.kenwood_lan_logins.is_empty());
        let file = std::fs::read_to_string(&window.app.paths.config_file_path).unwrap();
        assert!(!file.contains("konto7A"));
        let mut toasts = window.app.gui.chrome.toasts.iter();
        let told = |text: &str| text.starts_with("The radio settings were not changed");
        assert!(toasts.any(|toast| told(&toast.message)));
    }

    let mut window = Window::open(vec![pr20_tci_rig("tci", 40001, true)]);
    window.see();
    let station = window.app.config.cat_station.as_mut().unwrap();
    station.rigs[0].display_name = "Moje radio".to_string();
    window.click("Close");
    let file = std::fs::read_to_string(&window.app.paths.config_file_path).unwrap();
    assert!(file.contains("Moje radio"));
}

/// Dwa radia Hamlib: każde ma swój model i swój typ połączenia.
#[test]
fn v160_7a_two_hamlib_radios_share_neither_model_nor_connection() {
    let mut window = Window::open(vec![
        hamlib("tcp", "3073", ""),
        hamlib("ser", "1036", "COM7"),
    ]);
    window.app.config.cat_rig_model = "Yaesu FT-891".to_string();
    let host = crate::gui::net_label::host("TCP", Language::En);
    let first = texts(&window.see());
    assert!(first.contains("IC-7300 (ID: 3073)"), "{first}");
    assert!(first.contains(&host), "{first}");

    window.app.cat.selected_rig_idx = 1;
    let second = texts(&window.see());
    assert!(second.contains("FT-891 (ID: 1036)"), "{second}");
    assert!(!second.contains(&host), "{second}");
    window.click(tr(key::CAT_SETTINGS_CONN_TCP, Language::En));

    window.app.cat.selected_rig_idx = 0;
    window.click(tr(key::CAT_SETTINGS_CONN_SERIAL, Language::En));
    let station = window.app.config.cat_station.clone().unwrap();
    let RigBackendConfig::Hamlib(first) = &station.rigs[0].backend else {
        unreachable!()
    };
    assert_eq!(first.serial_port, "", "not the port of the other radio");
    window.app.cat.selected_rig_idx = 1;
    let second = texts(&window.see());
    assert!(second.contains(&host), "still TCP: {second}");
}

/// Port da się skasować do końca i wpisać od nowa; puste pole nie zmienia ustawienia.
#[test]
fn v160_7a_a_port_can_be_cleared_and_typed_again() {
    let mut window = Window::open(vec![rig(
        "flrig",
        RigBackendConfig::Flrig(FlrigConfig {
            host: "127.0.0.1".to_string(),
            port: 12345,
        }),
    )]);
    let port = |window: &Window| {
        let station = window.app.config.cat_station.as_ref().unwrap();
        match &station.rigs[0].backend {
            RigBackendConfig::Flrig(config) => config.port,
            _ => unreachable!(),
        }
    };
    let name = crate::gui::net_label::port("FLRig XML-RPC", Language::En);
    let tree = window.see();
    // Nazwę ma pole; napis obok trzyma ten sam tekst jako treść.
    let pos = tree.rect_of(&name).center();
    for pressed in [true, false] {
        window.events(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let release = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    window.events(vec![press(egui::Key::End), release(egui::Key::End)]);
    for _ in 0..5 {
        window.events(vec![
            press(egui::Key::Backspace),
            release(egui::Key::Backspace),
        ]);
    }
    assert_ne!(port(&window), 0);
    for digit in ["9", "9", "9", "8"] {
        window.events(vec![egui::Event::Text(digit.to_string())]);
    }
    assert_eq!(port(&window), 9998);
}

fn probed(model: &str, capabilities: RigCapabilities) -> RigProbeResult {
    RigProbeResult {
        reachable: true,
        identity: None,
        model: Some(model.to_string()),
        firmware: None,
        capabilities,
        state: None,
        safe_diagnostic: String::new(),
    }
}

/// Wynik testu stoi tylko przy radiu i ustawieniach, które były testowane. O możliwościach
/// radia, którego program nie zna, okno mówi „jeszcze nieznane”.
#[test]
fn v160_7a_a_test_result_belongs_to_its_radio() {
    let rigs = vec![
        pr20_tci_rig("a", 40001, true),
        pr20_tci_rig("b", 40002, true),
    ];
    let mut window = Window::open(rigs);
    let unknown = tr(key::CAT_SETTINGS_CAPS_UNKNOWN, Language::En);
    assert!(texts(&window.see()).contains(unknown));
    let station = window.app.config.cat_station.clone().unwrap();
    window.app.cat.probed_rig = Some(station.rigs[0].clone());
    window.app.cat.probe_result = Some(Ok(probed("SunSDR2-7A", RigCapabilities::all())));
    let first = texts(&window.see());
    assert!(first.contains("SunSDR2-7A"), "{first}");
    assert!(first.contains("PTT: yes"), "{first}");

    window.app.cat.selected_rig_idx = 1;
    let second = texts(&window.see());
    assert!(!second.contains("SunSDR2-7A"), "{second}");
    assert!(second.contains(unknown), "{second}");

    window.app.cat.selected_rig_idx = 0;
    window.app.config.cat_station.as_mut().unwrap().rigs[0] = pr20_tci_rig("a", 40009, true);
    assert!(!texts(&window.see()).contains("SunSDR2-7A"));
}

/// Okno ustawień dwóch radiów po udanym teście pierwszego.
pub(super) fn tested_radio(app: &mut SpLogApp) {
    let rigs = vec![
        pr20_tci_rig("SunSDR2", 40001, true),
        pr20_tci_rig("SunSDR2 PRO", 40002, true),
    ];
    let mut station = CatStationConfig::default();
    app.cat.probed_rig = Some(rigs[0].clone());
    station.rigs = rigs;
    app.config.cat_station = Some(station);
    app.cat.probe_result = Some(Ok(probed("SunSDR2", RigCapabilities::all())));
    app.gui.windows.show_cat_settings_window = true;
}

/// „Wykryte możliwości radia” mają słowo „jest” albo „brak” i czytelny napis w każdym motywie.
#[test]
fn v160_7a_radio_capabilities_are_readable_in_every_theme() {
    use crate::gui::theme::{ThemePreset, contrast_ratio};
    for preset in ThemePreset::ALL {
        let mut window = Window::open(vec![pr20_tci_rig("a", 40001, true)]);
        window.app.gui.appearance.theme_preset = preset;
        crate::gui::theme::ensure_applied(&window.ctx, preset, 1.0);
        let station = window.app.config.cat_station.clone().unwrap();
        window.app.cat.probed_rig = Some(station.rigs[0].clone());
        let capabilities = RigCapabilities {
            ptt: false,
            ..RigCapabilities::all()
        };
        window.app.cat.probe_result = Some(Ok(probed("SunSDR2", capabilities)));
        let tree = window.see();
        let named = |name, word| format!("{}: {word}", tr(name, Language::En));
        let no = named(key::CAT_SETTINGS_CAP_PTT, "no");
        let yes = named(key::CAT_SETTINGS_CAP_SPLIT, "yes");
        assert!(tree.has_label(&no), "{}", texts(&tree));
        assert!(tree.has_label(&yes), "{}", texts(&tree));
        let (app, ctx) = (&mut window.app, &window.ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| pr20_draw(app, ui));
        output.textures_delta.clear();
        let palette = preset.palette();
        let badge = |text: &str| text == no || text == yes;
        let mut seen = 0;
        for shape in &output.shapes {
            let egui::Shape::Text(text) = &shape.shape else {
                continue;
            };
            if badge(text.galley.text()) {
                seen += 1;
                let color = text.galley.job.sections[0].format.color;
                let ratio = contrast_ratio(color, palette.panel_bg);
                assert!(ratio >= 4.5, "{}: {ratio}", preset.id());
            }
        }
        assert_eq!(seen, 2, "{}", preset.id());
    }
}

/// Automatyczne łączenie to wola operatora: nie gasi go sesja bez radia ani wczesny zapis.
#[test]
fn v160_7a_a_session_without_the_radio_keeps_the_automatic_connection() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let mut app = pr20_app(vec![pr20_tci_rig("off", v160_closed_port(), true)]);
    app.gui.windows.show_cat_settings_window = false;
    app.config.cat_enabled = true;
    assert!(
        app.snapshot_config().cat_enabled,
        "before the radio answers"
    );
    app.start_cat_service();
    assert!(!app.cat.connected);
    assert!(app.snapshot_config().cat_enabled);
    app.stop_cat_service();
    assert!(
        !app.snapshot_config().cat_enabled,
        "the operator disconnected"
    );
    app.start_cat_service();
    assert!(app.snapshot_config().cat_enabled, "the operator connected");
    app.stop_cat_service();
}

/// Pasek stanu, Mini HUD i panel VFO nie podają częstotliwości, której nikt nie odczytał.
#[tokio::test]
async fn v160_7a_an_unknown_frequency_is_shown_as_unknown() {
    let bar: V150View = |app, ui| app.render_status_bar(ui);
    for (view, hud_bar) in [
        (bar, false),
        (v150_render_hud, false),
        (v150_render_hud, true),
    ] {
        let mut app = qso_form_test_app();
        app.config.compact_hud_mode = true;
        app.config.hud_operating_bar = hud_bar;
        app.gui.appearance.language = Language::En;
        app.entry.band = "40m".to_string();
        let said = texts(&v150_settle(&egui::Context::default(), &mut app, view));
        assert!(!said.contains("14.025"), "{said}");
        app.set_vfo_frequency(7_030_000);
        let said = texts(&v150_settle(&egui::Context::default(), &mut app, view));
        assert!(said.contains("7.030 MHz"), "{said}");
    }
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    let panel: V150View = crate::gui::vfo_panel::render_vfo_body;
    let tree = v150_settle(&egui::Context::default(), &mut app, panel);
    assert!(tree.has_label("The frequency of the radio is not known"));
    assert!(!texts(&tree).contains("14.025 MHz"), "{}", texts(&tree));
}

/// Miernik bez odczytu jest pusty, a nie „trochę wychylony”.
#[test]
fn v160_7a_a_meter_without_a_reading_shows_no_signal() {
    let bars = |app: &mut SpLogApp| {
        let screen = egui::vec2(1024.0, 600.0);
        let shapes = crate::gui::text_fit::settled(screen, |ui| {
            crate::gui::vfo_panel::render_vfo_body(app, ui);
        });
        let green = crate::gui::theme::ThemePreset::OperatorDark
            .palette()
            .success;
        let mut widths = shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(bar) if bar.fill == green => Some(bar.rect.width()),
            _ => None,
        });
        widths.next().unwrap_or_default()
    };
    let mut app = qso_form_test_app();
    // Stan radia, które podało tylko częstotliwość.
    app.cat.rig_state = crate::cat::rig::RigState::default();
    app.cat.connected = true;
    assert_eq!(bars(&mut app), 0.0, "no reading");
    app.cat.rig_state.s_meter_unit = "S9".to_string();
    app.cat.rig_state.s_meter_dbm = -73.0;
    assert!(bars(&mut app) > 100.0);
}

/// Moc, której radio nie podało, jest nieznana: ani `0 W`, ani moc z ustawień stacji.
#[test]
fn v160_7a_an_unread_power_is_shown_as_unknown() {
    let panel: V150View = crate::gui::vfo_panel::render_vfo_body;
    let mut app = qso_form_test_app();
    app.config.station.power_watts = 77;
    for transmits in [false, true] {
        app.cat.ptt_active = transmits;
        let tree = v150_settle(&egui::Context::default(), &mut app, panel);
        assert!(tree.has_label("PWR: — | SWR: —"), "{}", texts(&tree));
    }
    app.cat.rig_state.rf_power_watts = 50.0;
    let tree = v150_settle(&egui::Context::default(), &mut app, panel);
    assert!(tree.has_label("PWR: 50 W | SWR: —"), "{}", texts(&tree));
}

/// Filtr: przycisk działa tam, gdzie program umie wysłać zmianę, a panel pokazuje ją dopiero po
/// odpowiedzi radia.
#[tokio::test]
async fn v160_7a_the_filter_is_shown_only_after_the_radio_took_it() {
    let show = async |app: &mut SpLogApp| {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let snapshot = app.cat.runtime.snapshot();
        app.apply_active_rx_telemetry(&snapshot);
    };
    let panel: V150View = crate::gui::vfo_panel::render_vfo_body;
    let look = |app: &mut SpLogApp| v150_settle(&egui::Context::default(), app, panel);

    let mut app = qso_form_test_app();
    assert!(look(&mut app).is_disabled("FIL3 (500Hz)"), "no radio");
    let (runtime, _rigs) = scripted_station(&["fixed-1"]).await;
    app.cat.runtime = runtime;
    show(&mut app).await;
    assert!(look(&mut app).is_disabled("FIL3 (500Hz)"));

    let (runtime, rigs) = scripted_station(&["rig-1"]).await;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.cat.runtime = runtime;
    *rigs[0].1.mode.lock().unwrap() = "CW".to_string();
    show(&mut app).await;
    assert!(!look(&mut app).is_disabled("FIL3 (500Hz)"));
    assert_eq!(app.cat.vfo.filter_preset, "", "nobody chose a filter");
    app.gui.chrome.status_message = None;

    rigs[0].1.refuses_settings.store(true, Ordering::SeqCst);
    app.set_vfo_filter("FIL3", 500);
    show(&mut app).await;
    assert_eq!(app.cat.vfo.filter_preset, "", "the radio refused");
    assert_eq!(app.gui.chrome.status_message, None);

    rigs[0].1.refuses_settings.store(false, Ordering::SeqCst);
    app.set_vfo_filter("FIL3", 500);
    assert_eq!(app.cat.vfo.filter_preset, "", "no answer yet");
    assert!(wait_for_entry(&rigs[0].1.log, "SetPassband(500)").await);
    show(&mut app).await;
    assert_eq!(app.cat.vfo.filter_preset, "FIL3");
    let message = app.gui.chrome.status_message.as_deref();
    assert_eq!(message, Some("IF filter: FIL3 (500 Hz)"));
}

/// Kierunek anteny podaje tylko rotor: ani wartość startowa, ani cel polecenia nim nie są.
#[test]
fn v160_7a_the_direction_of_the_antenna_comes_only_from_the_rotator() {
    use crate::gui::world_map::antenna_azimuth;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    assert_eq!(antenna_azimuth(&app.cat.rotor_state), None);
    let panel: V150View = crate::gui::vfo_panel::render_vfo_body;
    let tree = v150_settle(&egui::Context::default(), &mut app, panel);
    assert!(!texts(&tree).contains("275"));
    assert!(tree.has_label("The rotator has not reported the direction of the antenna"));
    let turning = RotorState {
        azimuth_deg: 90.0,
        moving: true,
        ..RotorState::default()
    };
    assert_eq!(
        antenna_azimuth(&turning),
        None,
        "a target is not a position"
    );
    let north = RotorState {
        connected: true,
        ..RotorState::default()
    };
    assert_eq!(antenna_azimuth(&north), Some(0.0), "north is a direction");
    app.cat.rotor_state = north;
    let tree = v150_settle(&egui::Context::default(), &mut app, panel);
    assert!(tree.has_label("⌖ ROTOR: 0°"), "{}", texts(&tree));
}
