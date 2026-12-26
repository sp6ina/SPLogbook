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

/// `10B.1a` (`C-01`): logowanie KNS nie wycieka przez komunikat błędu (`FrameLog::error`,
/// `Last error:` z echa `##ID…` w `kenwood/lan.rs`) ani przez drugą ramkę `##ID` za krótką
/// odpowiedzią `##ID0;`.
#[test]
fn c_01_kns_login_is_redacted_in_errors_and_after_a_short_answer() {
    use crate::cat::frame_log::{KNS_ID_REDACTED, redact_kns_login};
    assert_eq!(
        redact_kns_login("##ID0;##ID000105admin04pass;".to_string()),
        format!("##ID0;{KNS_ID_REDACTED}")
    );
    assert_eq!(
        redact_kns_login("rx ##id1; tx ##Id00508admin12345678; ##ID;".to_string()),
        format!("rx ##id1; tx {KNS_ID_REDACTED} ##ID;")
    );
    // Komunikat błędu bez `;` — do końca linii, następna linia zostaje.
    assert_eq!(
        redact_kns_login(
            "unexpected Kenwood LAN login response: ##ID000105admin04pass\nnext".to_string()
        ),
        format!("unexpected Kenwood LAN login response: {KNS_ID_REDACTED}\nnext")
    );
    // Wiele krótkich odpowiedzi: bez rekursji, treść bez zmian.
    let many = "##ID1;".repeat(100_000);
    assert_eq!(redact_kns_login(many.clone()), many);

    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let kns = RigId::new("ts890").unwrap();
    registry
        .log_for(&kns)
        .error(|| "unexpected Kenwood LAN login response: ##ID000105admin04pass".to_string());
    let frames = registry.snapshot();
    assert!(
        frames.rigs[0].entries[0].text.contains(KNS_ID_REDACTED),
        "{:?}",
        frames.rigs[0].entries
    );
    let report = redact_report(
        "Last error: protocol error: ##ID0;##ID000105admin04pass;\n",
        &redactor(),
        &[],
    );
    for leak in ["admin", "04pass", "000105"] {
        assert!(!report.contains(leak), "wyciek {leak:?}: {report}");
    }
}

/// `10B.1a` (`C-02`): publiczne adresy po `:` doklejonym do słowa, IPv6 zakończone `::`
/// i IPv4-mapped IPv6 z portem bez nawiasów nie wyciekają; adresy widoczne (O8), czasy,
/// MAC i częstotliwości zostają.
#[test]
fn c_02_glued_trailing_and_mapped_addresses_are_redacted() {
    let text = "peer:203.0.113.5 host:203.0.113.5:4532 error:203.0.113.5 dead:203.0.113.5 \
                v6 2001:db8:1234:: end; mapped ::ffff:203.0.113.5:4992 x::ffff:203.0.113.6 \
                ip:2001:db8::7 sentence 203.0.113.8: refused; \
                keep peer:192.168.1.10:4532 ::ffff:192.168.1.1:4992 fe80::1 \
                time 19:23:57.123 mac 00:1c:2d:3e:4f:5a freq 14.074000";
    let out = redact_ip_addresses(text);
    for leak in ["203.0.113", "2001:db8"] {
        assert!(!out.contains(leak), "wyciek {leak:?}: {out}");
    }
    for kept in [
        "peer:[HOST]",
        "host:[HOST]:4532",
        "mapped [HOST]:4992",
        "sentence [HOST]: refused",
        "keep peer:192.168.1.10:4532",
        "::ffff:192.168.1.1:4992",
        "fe80::1",
        "time 19:23:57.123",
        "mac 00:1c:2d:3e:4f:5a",
        "freq 14.074000",
    ] {
        assert!(out.contains(kept), "brak {kept:?}: {out}");
    }
}

/// `10B.1a` (`C-03`): nazwy z konfiguracji bez rozróżniania wielkości liter i po
/// normalizacji (spacje, `[`/`]`), nazwy zapamiętane przez rejestr po zmianie konfiguracji
/// oraz ogólne wzorce `scheme://host[:port]` i `fqdn:port` są redagowane; porty szeregowe,
/// częstotliwości, znaki i miejsca w plikach źródłowych zostają.
#[test]
fn c_03_dns_names_are_redacted_case_insensitively_and_after_a_config_change() {
    let text = "cannot connect to RADIO.example.COM:4532\n\
                ws error: ws://shack.dyndns.org:40001/ closed; wss://k4\n\
                old ERR: dial old-shack.duckdns.org:4992 refused; peer:remote.example.net:50001\n\
                keep: localhost:4532 ws://localhost:50001 ws://192.168.1.5:50001 COM3 \
                /dev/ttyUSB0 SP6INA/P 14.074000 panicked at src/cat/hub.rs:120:5 file log.txt:3";
    let out = redact_report(text, &redactor(), &["  [radio.EXAMPLE.com]  ".to_string()]);
    for leak in [
        "radio.example",
        "RADIO.example",
        "shack.dyndns",
        "old-shack",
        "remote.example.net",
        "//k4",
    ] {
        assert!(!out.contains(leak), "wyciek {leak:?}:\n{out}");
    }
    for kept in [
        "[HOST]:4532",
        "ws://[HOST]:40001/",
        "localhost:4532",
        "ws://localhost:50001",
        "ws://192.168.1.5:50001",
        "COM3",
        "/dev/ttyUSB0",
        "SP6INA/P",
        "14.074000",
        "src/cat/hub.rs:120:5",
        "log.txt:3",
    ] {
        assert!(out.contains(kept), "brak {kept:?}:\n{out}");
    }

    // Host z poprzedniej konfiguracji (rejestr przeżywa restart środowiska CAT — O4).
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    registry.remember_hidden_hosts(["myshack".to_string()]);
    let rig = RigId::new("k4").unwrap();
    registry
        .log_for(&rig)
        .error(|| "cannot resolve MyShack (no route)".to_string());
    let frames = registry.snapshot();
    let hub = crate::cat::hub::RigHub::new().snapshot();
    let input = ReportInput {
        identity: BuildIdentity::current(),
        os: "Fedora".to_string(),
        generated_utc: jiff::Timestamp::UNIX_EPOCH,
        rigs: &[],
        hub: &hub,
        frames: &frames,
    };
    let report = build_report(&input, &redactor());
    assert!(!report.to_ascii_lowercase().contains("myshack"), "{report}");
    assert!(
        report.contains("cannot resolve [HOST] (no route)"),
        "{report}"
    );
}

/// `10B.1g` (`R2-01`): publiczny adres przed `:<słowo z liter a-f>` i `:port:<słowo>` oraz
/// adres IPv6 po etykiecie z dwukropkiem (`peer:::ffff:…`) nie wyciekają; ścieżki w stylu Rust
/// (`RigError::Connect`) i adresy widoczne zostają bez zmian.
#[test]
fn r2_01_addresses_followed_by_words_or_after_a_triple_colon_are_redacted() {
    for (text, expected) in [
        (
            "203.0.113.5:connection refused",
            "[HOST]:connection refused",
        ),
        ("203.0.113.5:failed", "[HOST]:failed"),
        ("203.0.113.5:eof", "[HOST]:eof"),
        ("203.0.113.5:4532:eof", "[HOST]:4532:eof"),
        ("203.0.113.5:4532:dead:", "[HOST]:4532:dead:"),
        ("203.0.113.5.Disconnected", "[HOST].Disconnected"),
        ("203.0.113.5abc", "[HOST]abc"),
        ("peer:203.0.113.5:closed", "peer:[HOST]:closed"),
        ("peer:::ffff:203.0.113.5", "peer:[HOST]"),
        ("host:::ffff:8.8.8.8:4992", "host:[HOST]:4992"),
        ("host:::ffff:8.8.8.8:4992:eof", "host:[HOST]:4992:eof"),
        ("peer:::ffff:192.168.1.5", "peer:::ffff:192.168.1.5"),
        (
            "2001:db8:1:2:3:4:5:6:connection refused",
            "[HOST]:connection refused",
        ),
        ("2001:db8::1:failed to connect", "[HOST]:failed to connect"),
        ("2001:db8::beefy", "[HOST]beefy"),
        // Nie adresy.
        ("RigError::Connect", "RigError::Connect"),
        (
            "core::db::error Bad::Connect",
            "core::db::error Bad::Connect",
        ),
        ("10.0.0.5:connection refused", "10.0.0.5:connection refused"),
        ("localhost ::1 19:23:57.123", "localhost ::1 19:23:57.123"),
        (
            "mac 00:1c:2d:3e:4f:5a 14.074000",
            "mac 00:1c:2d:3e:4f:5a 14.074000",
        ),
    ] {
        assert_eq!(redact_ip_addresses(text), expected, "{text:?}");
    }
    // Długi ciąg znaków adresowych: praca liniowa, treść bez zmian.
    let long = "ab:".repeat(100_000);
    assert_eq!(redact_ip_addresses(&long), long);
}

/// `10B.1g` (`R2-02`): nazwa z kropką końcową DNS (`fqdn.:port`) i host z taką kropką w
/// konfiguracji są redagowane jak bez kropki.
#[test]
fn r2_02_dns_root_dot_is_redacted() {
    assert_eq!(
        redact_dns_names("dial radio.example.com.:4532 refused"),
        "dial [HOST]:4532 refused"
    );
    assert_eq!(
        redact_dns_names("ws://radio.example.com.:4532/ and ws://shack.example.com."),
        "ws://[HOST]:4532/ and ws://[HOST]."
    );
    assert_eq!(redact_dns_names("file log.txt.:3"), "file log.txt.:3");
    let out = redact_report(
        "cannot resolve myshack (no route)",
        &redactor(),
        &["MyShack.".to_string()],
    );
    assert_eq!(out, "cannot resolve [HOST] (no route)");
    assert!(host_is_visible("localhost."));
}

/// Raport mówi, kto zakończył nadawanie, jak długo trwał `PTT OFF` i co wiadomo o `Unknown`,
/// a przyczyna z radia nie wynosi hasła ani adresu.
#[test]
fn v160_report_describes_transmission_without_secrets() {
    use crate::cat::tx_arbiter::{TxArbiterState, TxUnknownReason};
    use crate::cat::tx_insight::{
        TxInsight, TxJournalEntry, TxJournalKind, TxReading, TxSuspect, TxUnknownInfo,
    };
    use crate::cat::tx_stop::{TxStopFigures, TxStopTime};
    use std::time::Duration;

    let rig = RigId::new("ts890").unwrap();
    let utc = jiff::Timestamp::UNIX_EPOCH;
    let time = |last, worst| {
        Some(TxStopTime {
            last: Duration::from_micros(last),
            worst: Duration::from_micros(worst),
        })
    };
    let entry = |kind| TxJournalEntry {
        utc,
        rig_id: rig.clone(),
        kind,
    };
    let mut hub = crate::cat::hub::RigHub::new().snapshot();
    hub.tx_state = TxArbiterState::Unknown {
        rig_id: Some(rig.clone()),
        reason: TxUnknownReason::BackendError(
            "login password=hunter2 at radio.example.com:4992".to_string(),
        ),
    };
    hub.tx = TxInsight {
        unknown: Some(TxUnknownInfo {
            since: tokio::time::Instant::now(),
            since_utc: utc,
            generation: 7,
            suspects: vec![TxSuspect {
                rig_id: rig.clone(),
                off_tried: true,
                reading: TxReading::Missing,
            }],
        }),
        journal: vec![
            entry(TxJournalKind::WatchdogStopped(Duration::from_secs(180))),
            entry(TxJournalKind::WatchdogExhausted),
            entry(TxJournalKind::OperatorConfirmedReceive),
        ],
        figures: std::iter::once((
            rig.clone(),
            TxStopFigures {
                cancelled_on: 2,
                off_written: time(1_200, 8_400),
                off_confirmed: None,
            },
        ))
        .collect(),
    };
    let rigs = [RigConfig {
        id: rig.clone(),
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
    }];
    let out = build_report(
        &ReportInput {
            identity: BuildIdentity::current(),
            os: "Linux".to_string(),
            generated_utc: utc,
            rigs: &rigs,
            hub: &hub,
            frames: &FrameLogRegistry::default().snapshot(),
        },
        &redactor(),
    );
    for line in [
        "TX unknown since: 1970-01-01T00:00:00Z",
        "  ts890: PTT OFF tried: true; PTT reading: none",
        "PTT ts890: cancelled ON 2; OFF written: last 1.2 ms, longest 8.4 ms; receive read: —",
        "1970-01-01T00:00:00Z ts890: TX watchdog sent PTT OFF after 180 s",
        "1970-01-01T00:00:00Z ts890: no receive read after all PTT OFF attempts of the TX watchdog",
        "1970-01-01T00:00:00Z ts890: operator confirmed receive (not read from the radio), TX block removed",
    ] {
        assert!(
            out.lines().any(|found| found == line),
            "brak {line:?} w:\n{out}"
        );
    }
    for secret in ["hunter2", "radio.example.com"] {
        assert!(!out.contains(secret), "wyciek {secret:?} w:\n{out}");
    }
}
