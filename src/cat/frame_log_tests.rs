// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn rig(id: &str) -> RigId {
    RigId::new(id).expect("valid rig id")
}

fn texts(snapshot: &FrameLogSnapshot, id: &str) -> Vec<(FrameDirection, String)> {
    snapshot
        .rigs
        .iter()
        .find(|r| r.rig_id.as_str() == id)
        .map(|r| {
            r.entries
                .iter()
                .map(|e| (e.direction, e.text.clone()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn v150_frame_log_disabled_records_nothing_and_renders_nothing() {
    let registry = FrameLogRegistry::default();
    let tap = FrameTap::new(registry.log_for(&rig("ic7300")));
    let log = registry.log_for(&rig("ic7300"));
    let generation = registry.generation();
    for _ in 0..1000 {
        tap.record(FrameDirection::Tx, b"FA;");
        tap.record_lines(FrameDirection::Rx, b"RPRT 0\nRPRT 0\n");
        tap.record_redacted(FrameDirection::Tx, 30, KNS_ID_REDACTED);
        tap.record_binary_len(FrameDirection::Rx, 4096);
        tap.record_error(|| {
            panic!("treść błędu nie może być składana przy wyłączonej rejestracji")
        });
        log.event(|| panic!("treść zdarzenia nie może być składana przy wyłączonej rejestracji"));
        log.poll_timeout(1);
        log.reconnect(1, 1);
    }
    assert_eq!(registry.renders(), 0, "zero renderów i alokacji treści");
    assert_eq!(
        registry.generation(),
        generation,
        "brak zmian = brak nowej generacji"
    );
    let snapshot = registry.snapshot();
    assert!(!snapshot.enabled);
    assert!(snapshot.rigs.iter().all(|r| r.entries.is_empty()));
    assert!(
        snapshot
            .rigs
            .iter()
            .all(|r| r.stats == FrameStats::default())
    );
}

#[test]
fn v150_frame_log_capacity_truncation_and_overwrite() {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let tap = FrameTap::new(registry.log_for(&rig("ts590")));
    let long = vec![b'A'; MAX_FRAME_BYTES + 44];
    tap.record(FrameDirection::Tx, &long);
    for i in 0..FRAME_LOG_CAPACITY + 10 {
        tap.record(FrameDirection::Rx, format!("FA{i:011};").as_bytes());
    }
    let snapshot = registry.snapshot();
    let frames = &snapshot.rigs[0];
    assert_eq!(frames.entries.len(), FRAME_LOG_CAPACITY);
    assert_eq!(
        frames.stats.dropped, 11,
        "1 przycięta TX + 10 RX nadpisanych"
    );
    assert_eq!(frames.stats.truncated, 1);
    assert_eq!(frames.stats.tx, 1);
    assert_eq!(frames.stats.rx, (FRAME_LOG_CAPACITY + 10) as u64);
    assert_eq!(
        frames.entries.first().map(|e| e.text.as_str()),
        Some("FA00000000010;"),
        "najstarsze wpisy nadpisane"
    );

    let short = FrameLogRegistry::default();
    short.set_enabled(true);
    FrameTap::new(short.log_for(&rig("ts590"))).record(FrameDirection::Tx, &long);
    let entry = &short.snapshot().rigs[0].entries[0];
    assert_eq!(entry.len, MAX_FRAME_BYTES + 44);
    assert_eq!(
        entry.text,
        format!("{}…(+44 B)", "A".repeat(MAX_FRAME_BYTES))
    );
}

/// Serwer, który odpowiada megabajtem śmieci, nie zapełnia pamięci wpisami `ERR` i `EVENT`,
/// a skrócony wpis nadal nie pokazuje hasła.
#[test]
fn v160_7a_errors_and_events_have_a_length_limit() {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let tap = FrameTap::new(registry.log_for(&rig("tci")));
    let long = "ą".repeat(500_000);
    tap.log.error(|| long.clone());
    tap.log.event(|| long.clone());
    tap.log.error(|| format!("password=tajne7A {long}"));
    let frames = &registry.snapshot().rigs[0];
    assert_eq!(frames.entries.len(), 3);
    for entry in &frames.entries {
        assert!(entry.text.len() < 1100, "{} bytes", entry.text.len());
        assert!(entry.text.contains("…(+"));
        assert!(entry.len >= long.len(), "the full length is still told");
        assert!(!entry.text.contains("tajne7A"));
    }
    assert_eq!(frames.stats.truncated, 3);
}

#[test]
fn v150_frame_log_survives_service_restart_and_clears_on_demand() {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    // Pierwsza usługa radia.
    FrameTap::new(registry.log_for(&rig("k3"))).record(FrameDirection::Tx, b"IF;");
    // Restart usługi (nowy `CatRuntime`): ten sam bufor dla tego samego `RigId`.
    let after_restart = registry.log_for(&rig("k3"));
    after_restart.event(|| "Connecting -> Ready (session 2)".to_string());
    FrameTap::new(after_restart).record(FrameDirection::Rx, b"IF00014074000;");
    let snapshot = registry.snapshot();
    assert_eq!(
        texts(&snapshot, "k3"),
        vec![
            (FrameDirection::Tx, "IF;".to_string()),
            (
                FrameDirection::Event,
                "Connecting -> Ready (session 2)".to_string()
            ),
            (FrameDirection::Rx, "IF00014074000;".to_string()),
        ]
    );
    // Pauza zachowuje bufor.
    registry.set_enabled(false);
    assert_eq!(texts(&registry.snapshot(), "k3").len(), 3);
    // „Wyczyść” opróżnia bufor i liczniki.
    registry.clear();
    let cleared = registry.snapshot();
    assert_eq!(
        texts(&cleared, "k3"),
        Vec::<(FrameDirection, String)>::new()
    );
    assert_eq!(cleared.rigs[0].stats, FrameStats::default());
    assert!(cleared.generation > snapshot.generation);
}

#[test]
fn v150_frame_log_encodings_hex_text_utf16_and_binary_length() {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let tap = FrameTap::new(registry.log_for(&rig("mix")));
    tap.with_encoding(FrameEncoding::Binary)
        .record(FrameDirection::Tx, &[0xFE, 0xFE, 0x94, 0xE0, 0x03, 0xFD]);
    tap.record(FrameDirection::Rx, b"FA00014074000;\r\n\x01\xC3");
    let utf16: Vec<u8> = "IF00014074000;"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    tap.with_encoding(FrameEncoding::Utf16Le)
        .record(FrameDirection::Rx, &utf16);
    tap.record_binary_len(FrameDirection::Rx, 4096);
    tap.record_lines(
        FrameDirection::Rx,
        b"S1|slice 0 RF_frequency=14.074000\npartial",
    );
    assert_eq!(
        texts(&registry.snapshot(), "mix"),
        vec![
            (FrameDirection::Tx, "FE FE 94 E0 03 FD".to_string()),
            (
                FrameDirection::Rx,
                "FA00014074000;\\r\\n\\x01\\xC3".to_string()
            ),
            (FrameDirection::Rx, "IF00014074000;".to_string()),
            (FrameDirection::Rx, "[binary 4096 B]".to_string()),
            (
                FrameDirection::Rx,
                "S1|slice 0 RF_frequency=14.074000\\n".to_string()
            ),
            (FrameDirection::Rx, "partial".to_string()),
        ]
    );
}

#[test]
fn v150_frame_log_never_keeps_a_kns_login() {
    assert_eq!(
        redact_kns_login("##ID00508admin12345678;".to_string()),
        KNS_ID_REDACTED
    );
    assert_eq!(
        redact_kns_login("##id52sp6inasecret;".to_string()),
        KNS_ID_REDACTED,
        "bez rozróżniania wielkości liter"
    );
    assert_eq!(
        redact_kns_login("##CN1;##ID0123ab1234;FA;".to_string()),
        format!("##CN1;{KNS_ID_REDACTED}FA;")
    );
    assert_eq!(
        redact_kns_login("##ID1;".to_string()),
        "##ID1;",
        "odpowiedź radia zostaje"
    );
    assert_eq!(redact_kns_login("##ID0;".to_string()), "##ID0;");

    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let tap = FrameTap::new(registry.log_for(&rig("ts990")));
    tap.record(FrameDirection::Tx, b"##ID00508admin12345678;\r\n");
    let utf16: Vec<u8> = "##ID00508admin12345678;"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    tap.with_encoding(FrameEncoding::Utf16Le)
        .record(FrameDirection::Tx, &utf16);
    let snapshot = registry.snapshot();
    for (_, text) in texts(&snapshot, "ts990") {
        assert!(!text.contains("admin"), "{text}");
        assert!(!text.contains("12345678"), "{text}");
        assert!(text.starts_with(KNS_ID_REDACTED), "{text}");
    }
}

#[test]
fn v150_frame_log_errors_are_redacted_and_counters_follow_the_actor() {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let log = registry.log_for(&rig("flex"));
    log.error(|| "connect failed: password=hunter2 token=abc".to_string());
    log.poll_timeout(3);
    log.reconnect(2, 4);
    let snapshot = registry.snapshot();
    let frames = &snapshot.rigs[0];
    assert_eq!(frames.stats.err, 1);
    assert_eq!(frames.stats.timeouts, 1);
    assert_eq!(frames.stats.reconnects, 1);
    let err = &frames.entries[0].text;
    assert!(!err.contains("hunter2") && !err.contains("abc"), "{err}");
    assert!(snapshot.started_utc.is_some());
    assert!(
        frames
            .entries
            .windows(2)
            .all(|w| w[0].since_start <= w[1].since_start)
    );
}
