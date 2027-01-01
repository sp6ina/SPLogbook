// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Plik ustawień z pojedynczymi złymi wartościami (`G-10-MED-01`).

use super::*;
use crate::core::cat_config::RigConfig;
use crate::core::credentials::ConfigLoadError;
use serde_json::json;

/// Ustawienia, które nie są domyślne, z jedną zmianą w pliku.
fn settings_with(change: impl FnOnce(&mut Value)) -> String {
    let mut config = AppConfig::default();
    config.station.callsign = "SP0TST".to_string();
    config.cluster_host = "node.test".to_string();
    config.fldigi.log_port = 3_333;
    let mut value = serde_json::to_value(&config).unwrap();
    change(&mut value);
    value.to_string()
}

fn rig(id: &str) -> Value {
    json!({
        "id": id, "enabled": true, "display_name": id, "poll_interval_ms": 200,
        "backend": { "type": "Hamlib", "host": "127.0.0.1", "port": 4532 },
    })
}

#[test]
fn v160_7b_one_bad_value_does_not_reject_the_settings() {
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 5] = [
        ("font_scale", |v| v["font_scale"] = json!("bad")),
        ("cluster_port", |v| v["cluster_port"] = json!(-5)),
        ("wsjtx.port", |v| v["wsjtx"]["port"] = json!("2237")),
        ("bandmap", |v| v["bandmap"] = json!(7)),
        ("station", |v| v["station"]["power_watts"] = json!("x")),
    ];
    for (path, change) in changes {
        let data = settings_with(change);
        assert!(serde_json::from_str::<AppConfig>(&data).is_err(), "{path}");
        let (config, lost) = read(&data).unwrap();
        assert_eq!(lost.len(), 1, "{lost:?}");
        assert!(lost[0].starts_with(path), "{lost:?}");
        assert_eq!(config.station.callsign, "SP0TST", "{path}");
        assert_eq!(config.cluster_host, "node.test", "{path}");
        assert_eq!(config.fldigi.log_port, 3_333, "{path}");
    }
}

#[test]
fn v160_7b_several_bad_values_are_all_named_and_a_broken_file_is_refused() {
    let data = settings_with(|v| {
        v["font_scale"] = json!(null);
        v["wsjtx"]["port"] = json!("x");
        v["wsjtx"]["enabled"] = json!("x");
        v["wsjtx"]["multicast_group"] = json!("224.0.0.1");
    });
    let (config, lost) = read(&data).unwrap();
    assert_eq!(lost, ["font_scale", "wsjtx.enabled", "wsjtx.port"]);
    assert_eq!(config.wsjtx.multicast_group, "224.0.0.1");
    for broken in ["", "{", "\"x\"", "7"] {
        assert!(read(broken).is_err(), "{broken}");
    }
}

/// Radio z nieznanym albo błędnym sposobem połączenia wypada z listy; program nie zgaduje.
#[test]
fn v160_7b_a_radio_with_an_unknown_connection_is_left_out() {
    for change in [
        json!({ "type": "FromTheFuture" }),
        json!({ "type": "Hamlib", "host": "127.0.0.1", "port": "4532" }),
    ] {
        let data = settings_with(|v| {
            let mut bad = rig("rig-2");
            bad["backend"] = change;
            v["cat_station"] = json!({
                "schema_version": CURRENT_SCHEMA_VERSION,
                "rigs": [rig("rig-1"), bad],
                "active_tx": { "rig_id": "rig-2" },
            });
        });
        let (mut config, mut lost) = read(&data).unwrap();
        lost.extend(mend_values(&mut config));
        assert_eq!(lost, ["cat_station.rigs #2", "cat_station.active_tx"]);
        let station = config.cat_station.unwrap();
        let ids: Vec<&str> = station.rigs.iter().map(|rig| rig.id.as_str()).collect();
        assert_eq!(ids, ["rig-1"]);
        assert!(station.active_tx.is_none() && station.validate().is_ok());
    }
}

#[test]
fn v160_7b_values_out_of_range_go_back_to_the_defaults() {
    let data = settings_with(|v| {
        let mut slow = rig("rig-1");
        slow["poll_interval_ms"] = json!(1);
        v["cat_station"] = json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "rigs": [slow, rig("rig-1")],
        });
        v["cat_sharing_enabled"] = json!(true);
        v["cat_sharing_port"] = json!(8420);
    });
    let (mut config, lost) = read(&data).unwrap();
    assert_eq!(lost.len(), 0);
    let lost = mend_values(&mut config);
    assert_eq!(lost.len(), 3, "{lost:?}");
    assert!(config.validate().is_ok());
    let rigs: &[RigConfig] = &config.cat_station.as_ref().unwrap().rigs;
    assert_eq!((rigs.len(), rigs[0].poll_interval_ms), (1, 200));
    assert_eq!(
        config.cat_sharing_port,
        AppConfig::default().cat_sharing_port
    );
}

/// Operator dowiaduje się, co wróciło do domyślnych, a poprzedni plik zostaje obok.
#[test]
fn v160_7b_a_repaired_file_gets_one_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station_config.json");
    let data = settings_with(|v| {
        v["font_scale"] = json!("bad");
        v["cat_sharing_enabled"] = json!(true);
        v["cat_sharing_port"] = json!(8420);
    });
    std::fs::write(&path, &data).unwrap();
    let load = || AppConfig::load_without_secrets(&path).unwrap();
    let repair = load().repair.unwrap();
    assert_eq!(repair.lost, ["font_scale", "cat_sharing_port"]);
    let copy = repair.copy.unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), data);
    assert_eq!(load().repair.unwrap().copy, Some(copy));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), data);

    std::fs::write(&path, settings_with(|_| {})).unwrap();
    assert!(load().repair.is_none());
    // Plik z nowszego programu nadal jest odrzucany w całości.
    let newer = settings_with(|v| {
        v["schema_version"] = json!(crate::core::station::CURRENT_CONFIG_SCHEMA_VERSION + 1);
        v["font_scale"] = json!("bad");
    });
    std::fs::write(&path, newer).unwrap();
    let error = AppConfig::load_from_file(&path).unwrap_err();
    assert!(matches!(error, ConfigLoadError::Invalid(_)), "{error}");
}

/// `RD-3-LOW-03`: nieczytelny wyłącznik funkcji, która sama łączy się z siecią albo uruchamia
/// cudzy kod, zostaje wyłączony.
#[test]
fn v160_7c_an_unreadable_switch_stays_off() {
    for path in [
        "plugins_enabled",
        "qrz_auto_lookup",
        "callbook_cache_enabled",
    ] {
        let (config, lost) = read(&settings_with(|v| v[path] = json!("no"))).unwrap();
        assert_eq!(lost, [path]);
        assert_eq!(serde_json::to_value(&config).unwrap()[path], json!(false));
    }
    for bad in [json!({ "enabled": "no" }), json!("no")] {
        let (config, lost) = read(&settings_with(|v| v["wsjtx"] = bad)).unwrap();
        assert_eq!(lost.len(), 1);
        assert!(!config.wsjtx.enabled);
    }
}

/// `RD-3-MED-01`: jedno złe pole radia albo profilu stacji nie usuwa całego wpisu, a dobry czas
/// nie wraca do domyślnego razem ze złym.
#[test]
fn v160_7c_one_bad_field_does_not_drop_the_whole_entry() {
    let data = settings_with(|v| {
        let mut bad = rig("rig-1");
        bad["enabled"] = json!("yes");
        bad["display_name"] = json!("Shack");
        bad["command_timeout_ms"] = json!(1_500);
        v["cat_station"] = json!({ "schema_version": CURRENT_SCHEMA_VERSION, "rigs": [bad] });
    });
    let (config, lost) = read(&data).unwrap();
    assert_eq!(lost, ["cat_station.rigs #1.enabled"]);
    let rigs = config.cat_station.unwrap().rigs;
    assert_eq!((rigs.len(), rigs[0].display_name.as_str()), (1, "Shack"));
    assert_eq!(rigs[0].command_timeout_ms, 1_500);

    let data = settings_with(|v| {
        let mut slow = rig("rig-1");
        slow["poll_interval_ms"] = json!(1);
        slow["command_timeout_ms"] = json!(1_500);
        v["cat_station"] = json!({ "schema_version": CURRENT_SCHEMA_VERSION, "rigs": [slow] });
    });
    let (mut config, _) = read(&data).unwrap();
    assert_eq!(
        mend_values(&mut config),
        ["cat_station.rigs #1.poll_interval_ms"]
    );
    let rig = &config.cat_station.as_ref().unwrap().rigs[0];
    assert_eq!((rig.poll_interval_ms, rig.command_timeout_ms), (200, 1_500));
}

/// `RG-3-LOW-02`: kopia uszkodzonego pliku nie zawiera haseł, które miał w sobie stary plik.
#[test]
fn v160_7c_the_copy_of_a_damaged_file_has_no_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station_config.json");
    let data = settings_with(|v| {
        v["font_scale"] = json!("bad");
        v["qrz_password"] = json!("fake \\\" secret-1");
        v["rest_api_key"] = json!("secret-2");
    });
    std::fs::write(&path, &data).unwrap();
    let repair = AppConfig::load_without_secrets(&path)
        .unwrap()
        .repair
        .unwrap();
    let copy = std::fs::read_to_string(repair.copy.unwrap()).unwrap();
    assert!(!copy.contains("secret-"), "{copy}");
    let copied: Value = serde_json::from_str(&copy).unwrap();
    assert_eq!(copied["qrz_password"], json!(""));
    assert_eq!(copied["font_scale"], json!("bad"));
    assert_eq!(copied["cluster_host"], json!("node.test"));
}
