// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7B: wynik aktualizacji w oknie, jedna instalacja naraz oraz katalog, zgody
//! i katalog dodatków wtyczek.

use super::*;
use crate::cloud::updater::{
    HelperResultCategory, InstallationType, LatestRelease, ReleaseArchitecture, ReleaseAsset,
    ReleasePlatform, TrustedKey, UpdateAttemptId, UpdateStartupOutcome, UpdaterError,
    VerifiedReleaseManifest,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::text_fit::visible_texts;
use crate::plugins::marketplace::{MarketplaceError, bundled_catalog};
use std::path::Path;

const SCREEN: egui::Vec2 = egui::vec2(1300.0, 1000.0);

/// Teksty widoczne w oknie po kilku klatkach.
fn window_text(app: &mut SpLogApp, draw: fn(&mut SpLogApp, &egui::Context)) -> String {
    let ctx = egui::Context::default();
    let mut text = String::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| draw(app, ui.ctx()));
        output.textures_delta.clear();
        text = visible_texts(&output.shapes, SCREEN).join("\n");
    }
    text
}

fn toast_texts(app: &SpLogApp) -> Vec<String> {
    let all = app.gui.chrome.toasts.iter();
    all.map(|toast| toast.message.clone()).collect()
}

fn english_app() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

fn release() -> LatestRelease {
    use base64::Engine as _;
    use ed25519_dalek::{Signer as _, SigningKey};
    let signing = SigningKey::from_bytes(&[9; 32]);
    let trusted = [TrustedKey {
        key_id: "test",
        public_key: signing.verifying_key().to_bytes(),
        active: true,
        min_version: None,
        max_version: None,
    }];
    let name = "SPLogbook-Linux-x86_64.tar.gz";
    let manifest = serde_json::json!({
        "manifest_version": 1,
        "key_id": "test",
        "product": "SPLogbook",
        "version": "99.0.0",
        "channel": "stable",
        "minimum_updater_version": "1.1.0",
        "commit": "a".repeat(40),
        "assets": [{
            "platform": "linux", "arch": "x86_64", "package_type": "tar.gz",
            "filename": name, "size": 1, "sha256": "b".repeat(64),
        }],
    })
    .to_string();
    let signature = base64::engine::general_purpose::STANDARD
        .encode(signing.sign(manifest.as_bytes()).to_bytes());
    let verified_manifest = VerifiedReleaseManifest::verify_with_keys(
        manifest.as_bytes(),
        &signature,
        &trusted,
        &[],
        &[],
        "1.6.0",
    )
    .unwrap();
    let assets = vec![ReleaseAsset {
        name: name.to_string(),
        browser_download_url: "http://127.0.0.1:9/none".to_string(),
        digest: None,
        size: 1,
    }];
    let verified_asset = verified_manifest
        .select_asset_for_installation_type(
            ReleasePlatform::Linux,
            ReleaseArchitecture::X86_64,
            InstallationType::LinuxPortableTarGz,
            &assets,
        )
        .unwrap();
    LatestRelease {
        tag: "v99.0.0".to_string(),
        html_url: String::new(),
        body: String::new(),
        assets,
        verified_manifest,
        verified_asset,
    }
}

/// `D-08-MED-01`: drugie kliknięcie nie gubi wyniku trwającej instalacji. Zadania w tle nie
/// dostają tu czasu, więc nic nie jest pobierane.
#[tokio::test]
async fn v160_7b_a_second_click_keeps_the_running_installation() {
    let mut app = english_app();
    app.updates.update_available = Some(release());
    let (tx, rx) = std::sync::mpsc::channel();
    app.updates.update_install_rx = Some(rx);
    app.trigger_update_install();
    let outcome = crate::gui::state::UpdateInstallOutcome {
        message: "ready".to_string(),
        close_application: true,
    };
    assert!(
        tx.send(outcome).is_ok(),
        "the first receiver is still there"
    );
    app.poll_update_outcomes(&egui::Context::default());
    assert!(app.updates.pending_restart);
    // Program zaraz się zamknie: trzecie kliknięcie też niczego nie zaczyna.
    app.trigger_update_install();
    assert!(app.updates.update_install_rx.is_none());
}

/// `D-08-MED-07`: operator widzi, jak skończyła się aktualizacja.
#[test]
fn v160_7b_the_update_result_is_shown_in_the_window() {
    use HelperResultCategory as C;
    let outcome = |category, was_success| UpdateStartupOutcome {
        attempt_id: UpdateAttemptId::generate(),
        plan_digest: String::new(),
        result_category: category,
        exit_code: 12,
        helper_engine: "test".to_string(),
        backup_retained_bytes: 0,
        sanitized_diagnostic_summary: "technical detail".to_string(),
        was_success,
        restart_needed: false,
    };
    let cases = [
        (
            Ok(Some(outcome(C::AbortedPreApply, false))),
            "was not installed",
        ),
        (
            Ok(Some(outcome(C::FailedRollbackSucceeded, false))),
            "previous version of the program was restored",
        ),
        (
            Ok(Some(outcome(C::ManualInterventionRequired, false))),
            "backup",
        ),
        (
            Err(UpdaterError::Io("disk".to_string())),
            "could not be read",
        ),
    ];
    let program = tempfile::tempdir().unwrap();
    std::fs::create_dir(program.path().join(".rollback")).unwrap();
    for (result, expected) in cases {
        let mut app = english_app();
        app.updates.delivery = Some(crate::cloud::updater::UpdateDelivery::Manual);
        app.report_update_result(&result, program.path());
        assert!(app.updates.show_update_window, "{expected}");
        let text = window_text(&mut app, crate::gui::changelog::render_update_check_window);
        let text = text.replace('\n', " ");
        assert!(text.contains(expected), "{expected}: {text}");
        assert!(toast_texts(&app).join(" ").contains(expected), "{expected}");
    }
    let mut app = english_app();
    app.report_update_result(&Ok(Some(outcome(C::Success, true))), Path::new("/opt"));
    assert!(!app.updates.show_update_window, "success needs no window");
    assert!(toast_texts(&app).join(" ").contains("Update finished"));
    let mut app = english_app();
    app.report_update_result(&Ok(None), Path::new("/opt"));
    assert!(toast_texts(&app).is_empty() && !app.updates.show_update_window);
}

/// `D-08-MED-02`: wtyczki leżą przy danych programu. Skrypt z katalogu, z którego program
/// uruchomiono, nie jest wykonywany, ale operator dowiaduje się, gdzie został.
#[tokio::test]
async fn v160_7b_plugins_come_from_the_data_directory() {
    let data = tempfile::tempdir().unwrap();
    let started_in = tempfile::tempdir().unwrap();
    for (dir, name) in [(&data, "mine"), (&started_in, "foreign")] {
        let plugins = dir.path().join("plugins");
        std::fs::create_dir(&plugins).unwrap();
        let script = format!("fn on_startup() {{ log(\"{name}\"); }}");
        std::fs::write(plugins.join(format!("{name}.rhai")), script).unwrap();
    }
    let mut app = english_app();
    app.paths.config_file_path = data.path().join("databases").join("station_config.json");
    assert_eq!(app.config.plugins_dir, "plugins", "the default setting");
    app.start_plugins();
    let engine = &app.services.plugin_engine;
    assert!(engine.wait_idle(std::time::Duration::from_secs(10)));
    let names: Vec<String> = engine.infos().iter().map(|i| i.name.clone()).collect();
    assert_eq!(names, ["mine"]);

    let dir = app.plugins_directory();
    assert_eq!(dir, data.path().join("plugins"));
    app.look_for_left_behind_plugins(started_in.path(), &dir);
    let old = started_in.path().join("plugins");
    assert_eq!(app.plugins_ui.left_behind.as_deref(), Some(old.as_path()));
    assert!(toast_texts(&app).is_empty(), "the operator moved already");
    app.plugins_ui.show_manager = true;
    let text = window_text(&mut app, crate::gui::plugin_manager::render_plugin_manager);
    assert!(text.contains("Scripts are loaded from"), "{text}");
    assert!(text.contains("no longer loaded"), "{text}");

    // Przed przeniesieniem mówi o tym także komunikat przy starcie.
    std::fs::remove_dir_all(&dir).unwrap();
    app.look_for_left_behind_plugins(started_in.path(), &dir);
    assert!(toast_texts(&app).join(" ").contains("no longer loaded"));
    app.look_for_left_behind_plugins(data.path(), &dir);
    assert_eq!(app.plugins_ui.left_behind, None);
}

/// `G-08-MED-05`: bez zgody operatora wtyczka nie obraca anteny i nie zmienia formularza,
/// a ze zgodą antena dostaje z jednej porcji poleceń tylko ostatni obrót.
#[tokio::test]
async fn v160_7b_plugins_need_permission_for_the_rotor_and_the_form() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let rotctld = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut app = english_app();
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = rotctld.local_addr().unwrap().port();
    let script = r#"
        for azimuth in 1..51 { rotate(azimuth * 1.0); }
        set_qso_field("name", "Changed");
    "#;
    app.services.plugin_engine.eval(script).unwrap();
    app.process_plugin_commands();
    assert_eq!(app.entry.name, "");
    let short = std::time::Duration::from_millis(200);
    let call = tokio::time::timeout(short, rotctld.accept()).await;
    assert!(call.is_err(), "the rotor was called without permission");
    let refusals = [key::PLUGINS_FIELDS_REFUSED, key::PLUGINS_ROTOR_REFUSED];
    assert_eq!(toast_texts(&app), refusals.map(|k| tr(k, Language::En)));

    app.config.plugins_may_rotate = true;
    app.config.plugins_may_edit_qso = true;
    app.services.plugin_engine.eval(script).unwrap();
    app.process_plugin_commands();
    assert_eq!(app.entry.name, "Changed");
    let wait = std::time::Duration::from_secs(5);
    let (stream, _) = tokio::time::timeout(wait, rotctld.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line, "P 50.0 0.0\n");
    drop(rotctld);
    stream.get_mut().write_all(b"RPRT 0\n").await.unwrap();
}

/// Stare ustawienia nie mają zgód, więc wtyczki ich nie dostają.
#[test]
fn v160_7b_permissions_are_off_in_old_settings() {
    let new = AppConfig::default();
    assert!(!new.plugins_may_rotate && !new.plugins_may_edit_qso);
    let mut old = serde_json::to_value(new).unwrap();
    let fields = old.as_object_mut().unwrap();
    assert!(fields.remove("plugins_may_rotate").is_some());
    assert!(fields.remove("plugins_may_edit_qso").is_some());
    let config: AppConfig = serde_json::from_value(old).unwrap();
    assert!(!config.plugins_may_rotate && !config.plugins_may_edit_qso);
}

/// `G-08-MED-05`: najwyżej jedno zapytanie POTA naraz, bez powtórzeń i bez pustych.
#[tokio::test]
async fn v160_7b_plugin_lookups_go_one_at_a_time() {
    let mut app = english_app();
    // Referencja z samych znaków przestankowych nie ma o co pytać.
    app.services
        .plugin_engine
        .eval(r#"pota_lookup("!!!"); pota_lookup("--");"#)
        .unwrap();
    app.process_plugin_commands();
    assert!(app.plugins_ui.lookup_rx.is_none(), "no request");

    let (tx, rx) = std::sync::mpsc::channel();
    app.plugins_ui.lookup_rx = Some(rx);
    let script = r#"
        for n in 0..50 { pota_lookup("us-0001"); }
        for n in 10..60 { pota_lookup("PL-00" + n); }
    "#;
    app.services.plugin_engine.eval(script).unwrap();
    app.process_plugin_commands();
    assert_eq!(app.plugins_ui.lookup_queue.len(), 16);
    assert_eq!(app.plugins_ui.lookup_queue[0], "US-0001");
    assert_eq!(app.plugins_ui.lookup_queue[1], "PL-0010");
    app.poll_plugin_lookup();
    assert_eq!(app.plugins_ui.lookup_queue.len(), 16, "the first one runs");
    let answer = crate::plugins::bridge::PluginLookupResult::Error("busy".to_string());
    assert!(tx.send(answer).is_ok(), "its receiver was not replaced");
    app.poll_plugin_lookup();
    assert!(toast_texts(&app).join(" ").contains("busy"));
    assert_eq!(app.plugins_ui.lookup_queue.len(), 15, "then the next one");
    assert!(app.plugins_ui.lookup_rx.is_some());
}

/// `D-08-MED-09`, `G-08-MED-01`: program zna każdy dźwięk z wbudowanych wtyczek.
#[test]
fn v160_7b_sounds_of_bundled_plugins_are_known() {
    let mut names = Vec::new();
    for entry in bundled_catalog() {
        let source = entry.source.unwrap();
        for part in source.split("play_sound(\"").skip(1) {
            names.push(part.split('"').next().unwrap().to_string());
        }
    }
    assert!(names.contains(&"alert".to_string()), "{names:?}");
    for name in names {
        let mut app = english_app();
        crate::media::sounds::played::take();
        app.play_plugin_sound(&name);
        assert_eq!(crate::media::sounds::played::take().len(), 1, "{name}");
        assert!(toast_texts(&app).is_empty(), "{name}");
    }
}

/// Opis wtyczki, której polecenia program odrzuca, mówi o tym w każdym języku.
#[test]
fn v160_7b_descriptions_promise_only_what_the_script_does() {
    use crate::gui::marketplace::catalog_description;
    for entry in bundled_catalog() {
        let source = entry.source.clone().unwrap();
        let text = catalog_description(&entry, Language::En);
        let transmits = source.contains("send_cw(");
        assert_eq!(transmits, text.contains("may not transmit"), "{}", entry.id);
        if source.contains("send_voice(") {
            assert!(text.contains("transmits nothing"), "{}", entry.id);
        }
        if !source.contains("rotate(") && entry.category == "Rotor" {
            assert!(text.contains("does not turn"), "{}", entry.id);
        }
        for award in ["WAZ", "WAS", "WAC", "IOTA", "PGA"] {
            assert!(!text.contains(award), "{}: {award}", entry.id);
        }
    }
}

/// `D-08-MED-04`: błąd pobrania katalogu widać razem z listą wbudowaną.
#[test]
fn v160_7b_a_failed_catalogue_download_is_visible() {
    let mut app = english_app();
    app.marketplace.show_window = true;
    let (tx, rx) = std::sync::mpsc::channel();
    app.marketplace.fetch_rx = Some(rx);
    app.marketplace.loading = true;
    tx.send(Err(MarketplaceError::HttpStatus(503))).unwrap();
    let text = window_text(&mut app, crate::gui::marketplace::render_marketplace);
    let reason = Msg::new(key::MARKET_FETCH_ERROR)
        .arg("err", MarketplaceError::HttpStatus(503))
        .text(Language::En);
    assert!(text.contains(&reason), "{text}");
    assert!(text.contains(tr(key::MARKET_OFFLINE_FALLBACK, Language::En)));
    assert!(text.contains("POTA Helper"), "the built-in list: {text}");
    // Następne udane pobranie usuwa ostrzeżenie.
    let (tx, rx) = std::sync::mpsc::channel();
    app.marketplace.fetch_rx = Some(rx);
    tx.send(Ok(bundled_catalog())).unwrap();
    let text = window_text(&mut app, crate::gui::marketplace::render_marketplace);
    assert!(!text.contains(&reason), "{text}");
}

/// `RD-4-LOW-03`: komunikat wskazuje kopię tylko wtedy, gdy ona istnieje.
#[test]
fn v160_7c_the_manual_repair_names_only_an_existing_backup() {
    let dir = tempfile::tempdir().unwrap();
    let told = |engine: &str| {
        let mut app = english_app();
        let outcome = UpdateStartupOutcome {
            attempt_id: UpdateAttemptId::generate(),
            plan_digest: String::new(),
            result_category: HelperResultCategory::ManualInterventionRequired,
            exit_code: 12,
            helper_engine: engine.to_string(),
            backup_retained_bytes: 0,
            sanitized_diagnostic_summary: String::new(),
            was_success: false,
            restart_needed: false,
        };
        app.report_update_result(&Ok(Some(outcome)), dir.path());
        app.updates.update_install_status.clone().unwrap()
    };
    let msi = crate::cloud::updater::InstallationType::WindowsMsi.as_str();
    assert!(told("NativeRust").contains("installer"), "no backup");
    std::fs::create_dir(dir.path().join(".rollback")).unwrap();
    assert!(told("NativeRust").contains(".rollback"));
    assert!(
        !told(msi).contains(".rollback"),
        "the installer makes no such backup"
    );
}
