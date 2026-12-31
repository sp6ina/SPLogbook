// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przechwytywanie ramek CAT w każdej rodzinie transportów (`v1.5.0` #9, 9B.1) — wyłącznie
//! atrapy w pamięci (`tokio::io::duplex`) i lokalne gniazda `127.0.0.1`; zero sprzętu i RF.

use super::*;
use crate::cat::backend::RigBackend;
use crate::cat::rig::RigCommand;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn enabled_tap(id: &str) -> (FrameLogRegistry, FrameTap) {
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let tap = FrameTap::new(registry.log_for(&RigId::new(id).unwrap()));
    (registry, tap)
}

fn frames(registry: &FrameLogRegistry) -> Vec<(FrameDirection, String)> {
    registry
        .snapshot()
        .rigs
        .iter()
        .flat_map(|r| r.entries.iter().map(|e| (e.direction, e.text.clone())))
        .collect()
}

fn contains(frames: &[(FrameDirection, String)], dir: FrameDirection, text: &str) -> bool {
    frames.iter().any(|(d, t)| *d == dir && t == text)
}

#[tokio::test]
async fn v150_capture_icom_civ_frames_in_hex() {
    use crate::cat::native::icom::models::ICOM_IC7300;
    use crate::cat::native::transport::{
        SerialConfig, SerialDataBits, SerialFlowControl, SerialParity, SerialStopBits,
    };
    let (client_io, mut radio_io) = tokio::io::duplex(512);
    let config = SerialConfig {
        port_name: "COM_TEST".to_string(),
        baud_rate: 115_200,
        data_bits: SerialDataBits::Eight,
        stop_bits: SerialStopBits::One,
        parity: SerialParity::None,
        flow_control: SerialFlowControl::None,
        connect_timeout: Duration::from_millis(300),
        read_timeout: Duration::from_millis(300),
        write_timeout: Duration::from_millis(300),
        max_buffer_size: 1024,
    };
    let mut backend = crate::cat::native::icom::IcomCiVBackend::with_stream(
        client_io,
        config,
        ICOM_IC7300.clone(),
        Some(0x94),
    );
    let (registry, tap) = enabled_tap("ic7300");
    backend.attach_frame_tap(tap);
    let radio = tokio::spawn(async move {
        let mut buf = [0u8; 128];
        let _ = radio_io.read(&mut buf).await.unwrap();
        radio_io
            .write_all(&[0xFE, 0xFE, 0xE0, 0x94, 0xFB, 0xFD])
            .await
            .unwrap();
    });
    backend.connect().await.unwrap();
    backend
        .execute(&RigCommand::SetFrequency(7_074_000))
        .await
        .unwrap();
    radio.await.unwrap();
    let frames = frames(&registry);
    assert!(
        contains(
            &frames,
            FrameDirection::Tx,
            "FE FE 94 E0 05 00 40 07 07 00 FD"
        ),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "FE FE E0 94 FB FD"),
        "{frames:?}"
    );
}

#[tokio::test]
async fn v150_capture_kns_utf16_session_never_keeps_the_login() {
    use crate::cat::native::kenwood::lan::{KenwoodLanConfig, KenwoodLanTransport};
    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }
    let (client_io, mut radio_io) = tokio::io::duplex(1024);
    let config = KenwoodLanConfig::new("192.168.1.50")
        .with_model("TS-990S")
        .with_credentials("kenwood", "s3cret7");
    let radio = tokio::spawn(async move {
        let mut buf = [0u8; 256];
        let _ = radio_io.read(&mut buf).await.unwrap();
        radio_io.write_all(&utf16("##CN1;")).await.unwrap();
        let n = radio_io.read(&mut buf).await.unwrap();
        assert_eq!(
            &buf[..n],
            utf16("##ID77kenwoods3cret7;\r\n").as_slice(),
            "radio otrzymuje prawdziwe logowanie — redakcja dotyczy tylko diagnostyki"
        );
        radio_io.write_all(&utf16("##ID1;")).await.unwrap();
        let _ = radio_io.read(&mut buf).await;
    });
    let (registry, tap) = enabled_tap("ts990");
    let mut transport =
        KenwoodLanTransport::from_stream_tapped(Box::new(client_io), &config, Some(tap))
            .await
            .expect("handshake");
    transport.write_command("FA;").await.unwrap();
    let frames = frames(&registry);
    assert!(
        contains(&frames, FrameDirection::Tx, "##CN;\\r\\n"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "##CN1;"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Tx, KNS_ID_REDACTED),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "##ID1;"),
        "{frames:?}"
    );
    assert!(contains(&frames, FrameDirection::Tx, "FA;"), "{frames:?}");
    for (_, text) in &frames {
        assert!(
            !text.contains("kenwood") && !text.contains("s3cret7"),
            "{text}"
        );
    }
    transport.disconnect().await;
    radio.abort();
}

#[tokio::test]
async fn v150_capture_hamlib_lines() {
    use tokio::io::AsyncBufReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut reader = tokio::io::BufReader::new(reader);
        let mut line = String::new();
        for cmd in ["f", "m", "l STRENGTH", "v", "s", "l RFPOWER", "t"] {
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), cmd);
            line.clear();
            let reply: &[u8] = match cmd {
                "f" => b"14074000\n",
                "m" => b"USB\n2400\n",
                "l STRENGTH" => b"0.0\n",
                "v" => b"VFOA\n",
                "s" => b"0\nVFOA\n",
                "l RFPOWER" => b"1.0\n",
                _ => b"0\n",
            };
            writer.write_all(reply).await.unwrap();
        }
    });
    let mut backend = crate::cat::hamlib::HamlibBackend::new("127.0.0.1", port);
    let (registry, tap) = enabled_tap("hamlib");
    backend.attach_frame_tap(tap);
    backend.connect().await.unwrap();
    backend.poll().await.unwrap();
    server.await.unwrap();
    let frames = frames(&registry);
    assert!(contains(&frames, FrameDirection::Tx, "f\\n"), "{frames:?}");
    assert!(
        contains(&frames, FrameDirection::Rx, "14074000\\n"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "USB\\n"),
        "{frames:?}"
    );
    backend.disconnect().await;
}

#[tokio::test]
async fn v150_capture_flrig_xml_bodies_without_http_headers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("</methodCall>") {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0);
            seen.extend_from_slice(&buf[..n]);
        }
        let body = "<?xml version=\"1.0\"?><methodResponse><params><param><value><int>14074000</int></value></param></params></methodResponse>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let mut backend = crate::cat::flrig::FlrigBackend::new("127.0.0.1", port);
    let (registry, tap) = enabled_tap("flrig");
    backend.attach_frame_tap(tap);
    backend.connect().await.unwrap();
    server.await.unwrap();
    let frames = frames(&registry);
    assert!(
        frames
            .iter()
            .any(|(d, t)| *d == FrameDirection::Tx && t.contains("rig.get_vfo")),
        "{frames:?}"
    );
    assert!(
        frames
            .iter()
            .any(|(d, t)| *d == FrameDirection::Rx && t.contains("<int>14074000</int>")),
        "{frames:?}"
    );
    assert!(
        frames.iter().all(|(_, t)| !t.contains("Host:")),
        "nagłówki HTTP nie trafiają do bufora: {frames:?}"
    );
}

/// `10B.1e`: przerwana wymiana zamyka połączenie, a ramki z nowego nadal trafiają do
/// diagnostyki CAT.
#[tokio::test]
async fn d_10e_capture_flrig_continues_after_an_interrupted_exchange() {
    use crate::cat::rig::RigCommand;
    let (port, _log) =
        crate::cat::test_support::slow_flrig_server("rig.set_ptt", Duration::from_millis(200))
            .await;
    let mut backend = crate::cat::flrig::FlrigBackend::new("127.0.0.1", port);
    let (registry, tap) = enabled_tap("flrig");
    backend.attach_frame_tap(tap);
    backend.connect().await.unwrap();
    let on = RigCommand::SetPtt(true);
    let interrupted = tokio::time::timeout(Duration::from_millis(60), backend.execute(&on));
    assert!(interrupted.await.is_err());
    let before = frames(&registry).len();

    backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
    backend.poll().await.unwrap();
    let frames = frames(&registry);
    let after = &frames[before..];
    let expected = [
        (FrameDirection::Tx, "rig.set_ptt"),
        (FrameDirection::Rx, "<param></param>"),
        (FrameDirection::Tx, "rig.get_vfo"),
        (FrameDirection::Rx, "7030000"),
    ];
    assert!(after.len() >= expected.len(), "{after:?}");
    for ((direction, text), (wanted, part)) in after.iter().zip(expected) {
        assert!(*direction == wanted && text.contains(part), "{after:?}");
    }
}

#[tokio::test]
async fn v150_capture_tci_text_and_binary_length() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        ws.send(Message::Text("vfo:0,0,14074000;ready;".into()))
            .await
            .unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg
                && text.starts_with("vfo:0,0,7074000")
            {
                ws.send(Message::Binary(vec![0u8; 4096].into()))
                    .await
                    .unwrap();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    });
    let mut backend = crate::cat::tci::TciBackend::new("127.0.0.1", port);
    let (registry, tap) = enabled_tap("tci");
    backend.attach_frame_tap(tap);
    backend.connect().await.unwrap();
    backend
        .execute(&RigCommand::SetFrequency(7_074_000))
        .await
        .unwrap();
    // Ramka binarna (strumień audio/IQ) w pollu — rejestrowana wyłącznie jako długość.
    let _ = backend.poll().await;
    server.await.unwrap();
    let frames = frames(&registry);
    assert!(
        contains(&frames, FrameDirection::Rx, "vfo:0,0,14074000;ready;"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Tx, "vfo:0,0,7074000;"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "[binary 4096 B]"),
        "{frames:?}"
    );
}

#[tokio::test]
async fn v150_capture_flex_handshake_and_command_lines() {
    use crate::cat::native::flexradio::client::{FlexRadioConfig, FlexRadioConnection};
    use crate::cat::native::flexradio::protocol::FlexCommand;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(b"V1.4.0.0\nH1A2B3C4D\n").await.unwrap();
        let mut buf = [0u8; 256];
        let _ = stream.read(&mut buf).await.unwrap();
        stream
            .write_all(b"R1|0|\nS1A2B3C4D|radio callsign=SP6INA nickname=Shack\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let config = FlexRadioConfig {
        host: "127.0.0.1".to_string(),
        port,
        ..FlexRadioConfig::default()
    };
    let mut conn = FlexRadioConnection::connect(config).await.unwrap();
    let (registry, tap) = enabled_tap("flex");
    conn.set_frame_tap(Some(tap));
    conn.perform_handshake().await.unwrap();
    conn.send_command(&FlexCommand::new(1, "sub slice all"))
        .await
        .unwrap();
    let _ = conn.read_messages().await.unwrap();
    server.await.unwrap();
    let frames = frames(&registry);
    assert!(
        contains(&frames, FrameDirection::Rx, "V1.4.0.0\\n"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Tx, "C1|sub slice all\\n"),
        "{frames:?}"
    );
    assert!(
        contains(&frames, FrameDirection::Rx, "R1|0|\\n"),
        "{frames:?}"
    );
    assert!(
        contains(
            &frames,
            FrameDirection::Rx,
            "S1A2B3C4D|radio callsign=SP6INA nickname=Shack\\n"
        ),
        "O9: własny znak i nick Flex bez redakcji: {frames:?}"
    );
}

/// Usługa radia podłącza bufor do backendu (`attach_frame_tap`) i zapisuje zdarzenia cyklu
/// życia (`EVENT`) z generacją sesji.
#[tokio::test]
async fn v150_capture_rig_service_attaches_tap_and_records_lifecycle() {
    use crate::cat::backend::{BoxFuture, CatBackendKind};
    use crate::cat::rig::{RigCapabilities, RigError, RigState};
    use std::sync::atomic::AtomicBool;

    struct TappedRig {
        tap: Option<FrameTap>,
        attached: Arc<AtomicBool>,
    }
    impl RigBackend for TappedRig {
        fn attach_frame_tap(&mut self, tap: FrameTap) {
            self.attached.store(true, Ordering::SeqCst);
            self.tap = Some(tap);
        }
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Kenwood
        }
        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities::default()
        }
        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            if let Some(tap) = &self.tap {
                tap.record(FrameDirection::Tx, b"IF;");
            }
            Box::pin(std::future::ready(Ok(RigState {
                connected: true,
                frequency_hz: 14_074_000,
                ..Default::default()
            })))
        }
        fn execute<'a>(
            &'a mut self,
            _command: &'a RigCommand,
        ) -> BoxFuture<'a, Result<(), RigError>> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }

    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let rig_id = RigId::new("k4").unwrap();
    let attached = Arc::new(AtomicBool::new(false));
    let (service, mut handle) = crate::cat::service::RigService::spawn_with_frame_log(
        rig_id.clone(),
        Box::new(TappedRig {
            tap: None,
            attached: Arc::clone(&attached),
        }),
        Duration::from_millis(20),
        registry.log_for(&rig_id),
    );
    assert!(
        attached.load(Ordering::SeqCst),
        "tap podłączony przed startem aktora"
    );
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    let mut ready = false;
    for _ in 0..100 {
        let snapshot = registry.snapshot();
        let entries = &snapshot.rigs[0].entries;
        if entries
            .iter()
            .any(|e| e.direction == FrameDirection::Event && e.text.contains("Ready"))
            && entries.iter().any(|e| e.direction == FrameDirection::Tx)
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ready, "{:?}", registry.snapshot());
    let events: Vec<String> = registry.snapshot().rigs[0]
        .entries
        .iter()
        .filter(|e| e.direction == FrameDirection::Event)
        .map(|e| e.text.clone())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e.contains("-> Connecting (session 1)")),
        "{events:?}"
    );
    drop(handle);
}
