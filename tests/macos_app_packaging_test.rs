// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Durable contracts for the macOS app bundle (ADR-124).
//!
//! The tests read only the repository, so they run on every host. The built image is checked
//! by `scripts/verify_macos_app.sh` on macOS.

use std::fs;

use splogbook::cloud::updater::installation::MACOS_BUNDLE_IDENTIFIER;

fn read(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {path}: {error}"))
        .replace("\r\n", "\n")
}

fn plist_value<'a>(plist: &'a str, key: &str) -> &'a str {
    let (_, rest) = plist
        .split_once(&format!("<key>{key}</key>"))
        .unwrap_or_else(|| panic!("Info.plist has no {key}"));
    rest.split_once("<string>")
        .and_then(|(_, value)| value.split_once("</string>"))
        .map(|(value, _)| value)
        .unwrap_or_else(|| panic!("{key} is not a string"))
}

/// The updater recognizes the installation by this identifier.
#[test]
fn info_plist_matches_the_identifier_used_by_the_updater() {
    let plist = read("installer/macos/Info.plist");
    assert_eq!(
        plist_value(&plist, "CFBundleIdentifier"),
        MACOS_BUNDLE_IDENTIFIER
    );
    assert_eq!(plist_value(&plist, "CFBundleExecutable"), "SPLogbook");
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        assert_eq!(plist_value(&plist, key), "@VERSION@");
    }
}

/// Without these texts macOS denies access or ends the program.
#[test]
fn info_plist_explains_microphone_and_local_network_access() {
    let plist = read("installer/macos/Info.plist");
    for key in [
        "NSMicrophoneUsageDescription",
        "NSLocalNetworkUsageDescription",
    ] {
        assert!(!plist_value(&plist, key).trim().is_empty(), "{key}");
    }
}

#[test]
fn scripts_are_strict_and_never_raise_privileges() {
    for path in ["scripts/build_macos_app.sh", "scripts/verify_macos_app.sh"] {
        let script = read(path);
        assert!(script.contains("set -euo pipefail"), "{path}");
        for line in script.lines().filter(|l| !l.trim_start().starts_with('#')) {
            for forbidden in ["sudo", "curl", "brew ", "xattr", "spctl --master-disable"] {
                assert!(!line.contains(forbidden), "{path}: {line}");
            }
        }
    }
}

/// The image is not notarized, so it must not reach the signed release (ADR-72, ADR-124).
#[test]
fn macos_image_is_built_in_ci_but_stays_out_of_the_release() {
    let ci = read(".github/workflows/ci.yml");
    for step in [
        "bash scripts/build_macos_app.sh",
        "bash scripts/verify_macos_app.sh",
    ] {
        assert!(ci.contains(step), "ci.yml: {step}");
    }
    let release = read(".github/workflows/build-and-release.yml").to_lowercase();
    for forbidden in [".dmg", "macos"] {
        assert!(
            !release.contains(forbidden),
            "release workflow: {forbidden}"
        );
    }
}

/// On other systems a portable marker must not lead to unpacking a Linux archive.
#[test]
fn in_app_update_refuses_other_platforms_before_any_download() {
    let updater = read("src/cloud/updater.rs");
    let (_, body) = updater
        .split_once("pub async fn install_update(")
        .expect("install_update");
    let gate = body
        .find(r#"if cfg!(not(any(target_os = "windows", target_os = "linux")))"#)
        .expect("platform gate");
    let first_step = body.find("current_exe()").expect("first update step");
    assert!(gate < first_step, "the gate must be the first step");
}
