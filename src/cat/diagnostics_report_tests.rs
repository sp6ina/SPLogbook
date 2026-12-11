// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cat::frame_log::{FrameDirection, FrameEncoding, FrameLogRegistry, FrameTap};
use crate::cat::routing::RigId;
use crate::core::cat_config::{FlrigConfig, IcomConfig, KenwoodConfig};

fn redactor() -> Redactor {
    Redactor::new(vec!["/home/jan".to_string()], Some("jan".to_string()))
}

#[test]
fn v150_cat_report_host_policy_o8() {
    for visible in [
        "127.0.0.1",
        "::1",
        "localhost",
        "LOCALHOST",
        "10.0.0.5",
        "172.16.3.4",
        "192.168.1.10",
        "169.254.1.1",
        "0.0.0.0",
        "fe80::1",
        "fd12:3456::1",
        "::ffff:192.168.1.1",
        "[::1]",
    ] {
        assert!(host_is_visible(visible), "{visible} powinien być widoczny");
    }
    for hidden in [
        "8.8.8.8",
        "172.32.0.1",
        "2001:4860:4860::8888",
        "::ffff:8.8.8.8",
        "radio.example.com",
        "my-k4",
    ] {
        assert!(!host_is_visible(hidden), "{hidden} powinien być ukryty");
    }
}

#[test]
fn v150_cat_report_redacts_public_addresses_in_text() {
    let text = "connect 8.8.8.8:4992 failed; local 192.168.1.10:4532 ok; v6 2001:db8::1, \
                mapped ::ffff:8.8.8.8 and ::ffff:192.168.1.1; ip=1.2.3.4; loop ::1 127.0.0.1; \
                time 19:23:57.123; freq RF_frequency=14.074000; mac 00:1c:2d:3e:4f:5a; \
                hex FE FE 94 E0 03 FD; FA00014074000;";
    assert_eq!(
        redact_ip_addresses(text),
        "connect [HOST]:4992 failed; local 192.168.1.10:4532 ok; v6 [HOST], \
         mapped [HOST] and ::ffff:192.168.1.1; ip=[HOST]; loop ::1 127.0.0.1; \
         time 19:23:57.123; freq RF_frequency=14.074000; mac 00:1c:2d:3e:4f:5a; \
         hex FE FE 94 E0 03 FD; FA00014074000;"
    );
}

#[test]
fn v150_cat_report_redaction_d18() {
    let text = "cannot connect to radio.example.com:4992\n\
                rigctld /home/jan/.local/share/pty/ttyV0 and /dev/ttyUSB0 and COM3\n\
                login password=hunter2 token=abc123 api_key=XYZ\n\
                Authorization: Basic c3A2aW5hOnNlY3JldA==\n\
                pos grid=JO81LC grid: JO81 gridsquare=JO81LC lat=51.1 lon=17.03 qth=Wroclaw Krzyki\n\
                own call SP6INA nick Shack";
    let out = redact_report(text, &redactor(), &["radio.example.com".to_string()]);
    for secret in [
        "radio.example.com",
        "/home/jan",
        "hunter2",
        "abc123",
        "XYZ",
        "c3A2aW5hOnNlY3JldA",
        "JO81",
        "51.1",
        "17.03",
        "Wroclaw",
    ] {
        assert!(!out.contains(secret), "wyciek {secret:?} w:\n{out}");
    }
    assert!(out.contains("[HOST]:4992"), "{out}");
    assert!(
        out.contains("~/.local/share/pty/ttyV0"),
        "PTY w $HOME przez redact_home: {out}"
    );
    assert!(
        out.contains("/dev/ttyUSB0") && out.contains("COM3"),
        "nazwy portów widoczne: {out}"
    );
    assert!(
        out.contains("own call SP6INA nick Shack"),
        "O9: własny znak bez redakcji: {out}"
    );
}

#[test]
fn v150_cat_report_contains_identity_sessions_and_all_frames() {
    let icom = RigId::new("ic7300").unwrap();
    let kns = RigId::new("ts890").unwrap();
    let rigs = vec![
        RigConfig {
            id: icom.clone(),
            enabled: true,
            display_name: "IC-7300".to_string(),
            backend: RigBackendConfig::Icom(IcomConfig {
                port_name: "/dev/ttyUSB0".to_string(),
                ..IcomConfig::default()
            }),
            poll_interval_ms: 250,
            command_timeout_ms: 1500,
        },
        RigConfig {
            id: kns.clone(),
            enabled: true,
            display_name: "TS-890S".to_string(),
            backend: RigBackendConfig::Kenwood(KenwoodConfig {
                transport: KenwoodTransportConfig::Lan {
                    host: "radio.example.com".to_string(),
                    port: 60000,
                },
                ..KenwoodConfig::default()
            }),
            poll_interval_ms: 500,
            command_timeout_ms: 1500,
        },
        RigConfig {
            id: RigId::new("flrig").unwrap(),
            enabled: false,
            display_name: "FLRig".to_string(),
            backend: RigBackendConfig::Flrig(FlrigConfig::default()),
            poll_interval_ms: 250,
            command_timeout_ms: 1500,
        },
    ];
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let icom_tap = FrameTap::new(registry.log_for(&icom)).with_encoding(FrameEncoding::Binary);
    icom_tap.record(FrameDirection::Tx, &[0xFE, 0xFE, 0x94, 0xE0, 0x03, 0xFD]);
    let kns_tap = FrameTap::new(registry.log_for(&kns));
    kns_tap.record(FrameDirection::Tx, b"##CN;\r\n");
    kns_tap.record(FrameDirection::Tx, b"##ID00508admin12345678;\r\n");
    registry
        .log_for(&kns)
        .error(|| "cannot connect to radio.example.com:60000 password=hunter2".to_string());
    let frames = registry.snapshot();
    let hub = crate::cat::hub::RigHub::new().snapshot();
    let identity = BuildIdentity::current();
    let input = ReportInput {
        identity,
        os: "Fedora Linux 45 (x86_64)".to_string(),
        generated_utc: jiff::Timestamp::UNIX_EPOCH,
        rigs: &rigs,
        hub: &hub,
        frames: &frames,
    };
    let report = build_report(&input, &redactor());

    assert!(report.contains(identity.package_version), "{report}");
    assert!(report.contains(identity.target_os), "{report}");
    assert!(report.contains("OS: Fedora Linux 45 (x86_64)"));
    assert!(report.contains("TX arbiter:"));
    assert!(report.contains("== Rig ic7300 (IC-7300)"));
    assert!(report.contains("Transport: serial /dev/ttyUSB0"));
    assert!(report.contains("Transport: TCP [HOST]:60000"), "{report}");
    assert!(
        report.contains("== Rig flrig (FLRig)") && report.contains("127.0.0.1"),
        "{report}"
    );
    assert!(report.contains("FE FE 94 E0 03 FD"));
    assert!(report.contains("##CN;\\r\\n"));
    assert!(report.contains("##ID[REDACTED];"));
    for leak in ["admin", "12345678", "hunter2", "radio.example.com"] {
        assert!(!report.contains(leak), "wyciek {leak:?}:\n{report}");
    }
    assert_eq!(
        redact_report(&report, &redactor(), &["radio.example.com".to_string()]),
        report,
        "raport jest już zredagowany (redakcja idempotentna)"
    );
}

#[test]
fn v150_cat_report_file_name_and_os() {
    let t: jiff::Timestamp = "2026-12-11T19:23:57Z".parse().unwrap();
    assert_eq!(
        report_file_name(t),
        "splogbook-cat-diagnostics-20261211T192357Z.txt"
    );
    let os = os_description();
    assert!(os.contains(std::env::consts::ARCH), "{os}");
}
