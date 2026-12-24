// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::station::{WorkspaceFile, workspace_profile_presets};

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

/// Konfiguracja z dwoma radiami i dwoma kluczami; w użyciu są `Dom` i `Szybki`.
fn station() -> AppConfig {
    let mut config = AppConfig::default();
    config.cat_host = "192.168.1.9".into();
    config.cat_port = 4600;
    config.cw.keyer.wpm = 18;
    assert!(save_set(&mut config, SetKind::Cat, "Teren"));
    assert!(save_set(&mut config, SetKind::Cw, "Wolny"));
    config.cat_host = "127.0.0.1".into();
    config.cat_port = 4532;
    config.cw.keyer.wpm = 32;
    assert!(save_set(&mut config, SetKind::Cat, "  Dom\n "));
    assert!(save_set(&mut config, SetKind::Cw, "Szybki"));
    config
}

fn profile() -> WorkspaceProfile {
    workspace_profile_presets().remove(0)
}

#[test]
fn v160_2b_a_set_holds_the_whole_connection() {
    let mut config = station();
    assert_eq!(set_names(&config, SetKind::Cat), ["Teren", "Dom"]);
    let field = config.station_sets.cat[0].settings.clone();
    let home = CatSettings::of(&config);
    assert_ne!(field, home);
    field.clone().write_to(&mut config);
    assert_eq!(
        (config.cat_host.as_str(), config.cat_port),
        ("192.168.1.9", 4600)
    );
    assert_eq!(CatSettings::of(&config), field);
    // Zapis pod tą samą nazwą zastępuje zestaw.
    assert!(save_set(&mut config, SetKind::Cat, "Dom"));
    assert_eq!(config.station_sets.cat.len(), 2);
    assert_eq!(config.station_sets.cat[1].settings, field);
    assert!(!save_set(&mut config, SetKind::Cat, " \t"));
}

#[test]
fn v160_2b_renaming_a_set_keeps_the_profiles_linked() {
    let mut config = station();
    let mut linked = profile();
    linked.cat_profile = Some("Dom".into());
    linked.cw_profile = Some("Dom".into());
    config.workspace_profiles = vec![linked];
    let rename = |config: &mut AppConfig, old, new| rename_set(config, SetKind::Cat, old, new);
    assert_eq!(rename(&mut config, "Dom", "Teren"), Err(RenameError::Taken));
    assert_eq!(rename(&mut config, "Dom", " "), Err(RenameError::Empty));
    assert_eq!(rename(&mut config, "Brak", "X"), Err(RenameError::NotFound));
    assert_eq!(rename(&mut config, "Dom", "Baza"), Ok(()));
    let linked = &config.workspace_profiles[0];
    assert_eq!(linked.cat_profile.as_deref(), Some("Baza"));
    assert_eq!(
        linked.cw_profile.as_deref(),
        Some("Dom"),
        "another kind of set"
    );

    delete_set(&mut config, SetKind::Cat, "Baza");
    let linked = config.workspace_profiles[0].clone();
    let changes = ProfileChanges::of(&linked, &config, &[]);
    assert_eq!(changes.cat, SetChange::Missing("Baza".into()));
    assert!(changes.needs_question() && !changes.touches_radio());
}

#[test]
fn v160_2b_a_profile_without_links_changes_only_the_layout() {
    let config = station();
    let changes = ProfileChanges::of(&profile(), &config, &names(&["pota"]));
    assert_eq!(changes, ProfileChanges::default());
    assert!(!changes.needs_question());
    // Profil ze starszej wersji nie ma nowych pól.
    let mut json = serde_json::to_value(profile()).unwrap();
    let fields = json.as_object_mut().unwrap();
    for field in ["switch_plugins", "links_unconfirmed", "enabled_plugins"] {
        fields.remove(field);
    }
    let old: WorkspaceProfile = serde_json::from_value(json).unwrap();
    assert!(!ProfileChanges::of(&old, &config, &names(&["pota"])).needs_question());
}

#[test]
fn v160_2b_the_preview_names_both_sides_of_the_change() {
    let config = station();
    let mut wanted = profile();
    wanted.cat_profile = Some("Teren".into());
    wanted.cw_profile = Some("Szybki".into());
    let changes = ProfileChanges::of(&wanted, &config, &[]);
    assert_eq!(
        changes.cat,
        SetChange::Switch {
            from: Some("Dom".into()),
            to: "Teren".into()
        }
    );
    assert_eq!(changes.cw, SetChange::Same("Szybki".into()));
    assert!(changes.touches_radio());

    let mut unsaved = config;
    unsaved.cat_port = 4999;
    let changes = ProfileChanges::of(&wanted, &unsaved, &[]);
    assert_eq!(
        changes.cat,
        SetChange::Switch {
            from: None,
            to: "Teren".into()
        }
    );
}

#[test]
fn v160_2b_plugins_are_switched_one_by_one() {
    let mut config = station();
    let installed = names(&["alarm", "pota", "stats"]);
    assert_eq!(
        config.disabled_plugins,
        names(&[]),
        "an old configuration keeps all"
    );
    set_plugin_enabled(&mut config, "pota", false);
    set_plugin_enabled(&mut config, "pota", false);
    assert_eq!(config.disabled_plugins, names(&["pota"]));

    let mut wanted = profile();
    wanted.enabled_plugins = names(&["pota", "alarm", "gone"]);
    assert!(!ProfileChanges::of(&wanted, &config, &installed).needs_question());
    wanted.switch_plugins = true;
    let changes = ProfileChanges::of(&wanted, &config, &installed);
    assert_eq!(changes.plugins.turn_on, names(&["pota"]));
    assert_eq!(changes.plugins.turn_off, names(&["stats"]));
    assert_eq!(changes.plugins.missing, names(&["gone"]));
    apply_plugin_change(&mut config, &changes.plugins);
    assert_eq!(config.disabled_plugins, names(&["stats"]));

    // Pusta lista z włączonym przełącznikiem wyłącza wszystkie.
    wanted.enabled_plugins.clear();
    let changes = ProfileChanges::of(&wanted, &config, &installed);
    assert_eq!(changes.plugins.turn_off, names(&["alarm", "pota"]));
}

/// Plik układu przenosi same nazwy: bez adresów, ścieżek, haseł i kluczy nadawcy, a u odbiorcy
/// czekają na potwierdzenie.
#[test]
fn v160_2b_a_layout_file_carries_names_only() {
    let mut config = station();
    config.cat_custom_rigctld_path = "/opt/sekret/rigctld".into();
    config.qrz_password = "haslo-qrz".into();
    config.cw.keyer.port = "/dev/ttyUSB7".into();
    assert!(save_set(&mut config, SetKind::Cat, "Dom"));
    assert!(save_set(&mut config, SetKind::Cw, "Szybki"));
    let mut sent = profile();
    sent.cat_profile = Some("Dom\u{7}".into());
    sent.cw_profile = Some("  ".into());
    sent.switch_plugins = true;
    sent.enabled_plugins = names(&["pota", "pota", " "]);
    let text = serde_json::to_string(&WorkspaceFile {
        version: WorkspaceFile::CURRENT_VERSION,
        workspace: sent,
    })
    .unwrap();
    for secret in ["sekret", "haslo-qrz", "ttyUSB7", "127.0.0.1", "4532"] {
        assert!(!text.contains(secret), "{secret}");
    }

    let mut received = serde_json::from_str::<WorkspaceFile>(&text)
        .unwrap()
        .workspace;
    distrust_links(&mut received);
    assert_eq!(received.cat_profile.as_deref(), Some("Dom"));
    assert_eq!(received.cw_profile, None);
    assert_eq!(received.enabled_plugins, names(&["pota"]));
    let changes = ProfileChanges::of(&received, &station(), &names(&["pota"]));
    assert!(changes.unconfirmed && changes.needs_question());

    let mut plain = profile();
    distrust_links(&mut plain);
    assert!(!plain.links_unconfirmed, "nothing to confirm");
}
