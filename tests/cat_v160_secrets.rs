// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5A (`F-LOW-07`): konto i hasło LAN Kenwood nie wychodzą poza gniazdo radia.
//!
//! Radio-atrapa na `127.0.0.1` odsyła echo ramki logowania: całe, ucięte z przodu w każdym
//! miejscu, ucięte z tyłu i w kawałkach. Test przeszukuje potem błąd sesji, zdarzenia, bufor
//! diagnostyki, log programu i wynik testu połączenia.

use splogbook::cat::backend::RigBackend;
use splogbook::cat::frame_log::FrameLogRegistry;
use splogbook::cat::native::kenwood::KenwoodBackend;
use splogbook::cat::native::kenwood::lan::KenwoodLanConfig;
use splogbook::cat::native::registry::{KENWOOD_TS890S, KENWOOD_TS990S};
use splogbook::cat::routing::RigId;
use splogbook::cat::service::RigService;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Sztuczne dane logowania; mieszczą się w limicie TS-990S (8 znaków).
const USER: &str = "kontoQwe";
const PASS: &str = "tajne7Qz";

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        LOG.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

/// Co radio odsyła zamiast `##ID1;`.
#[derive(Debug, Clone, Copy)]
enum Echo {
    /// Ramka bez pierwszych `n` znaków.
    WithoutHead(usize),
    /// Ramka bez ostatnich `n` znaków i bez średnika; potem radio zamyka połączenie.
    WithoutTail(usize),
    /// Cała ramka w dwóch kawałkach, przecięta po `n` bajtach.
    Split(usize),
}

fn encode(text: &str, utf16: bool) -> Vec<u8> {
    if utf16 {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

/// Uruchamia radio, które na każde logowanie odpowiada `echo`, i zwraca konfigurację łącza.
async fn echoing_radio(model: &str, pass: &str, echo: Echo) -> KenwoodLanConfig {
    let utf16 = model.contains("990");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = KenwoodLanConfig::new("127.0.0.1")
        .with_model(model)
        .with_credentials(USER, pass);
    config.port = listener.local_addr().unwrap().port();
    let login = if utf16 {
        format!("##ID{}{}{USER}{pass};", USER.len(), pass.chars().count())
    } else {
        format!(
            "##ID0{:02}{:02}{USER}{pass};",
            USER.len(),
            pass.chars().count()
        )
    };
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = [0_u8; 256];
            let _ = socket.read(&mut buffer).await;
            let _ = socket.write_all(&encode("##CN1;", utf16)).await;
            let _ = socket.read(&mut buffer).await;
            match echo {
                Echo::WithoutHead(n) => {
                    let _ = socket.write_all(&encode(&login[n..], utf16)).await;
                }
                Echo::WithoutTail(n) => {
                    let kept: String = login.chars().take(login.chars().count() - n).collect();
                    let _ = socket.write_all(&encode(&kept, utf16)).await;
                    continue;
                }
                Echo::Split(n) => {
                    let bytes = encode(&login, utf16);
                    let _ = socket.write_all(&bytes[..n]).await;
                    let _ = socket.flush().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let _ = socket.write_all(&bytes[n..]).await;
                }
            }
            // Radio trzyma połączenie, dopóki program go nie zamknie.
            tokio::spawn(async move { while matches!(socket.read(&mut buffer).await, Ok(1..)) {} });
        }
    });
    config
}

fn backend(model: &str, config: KenwoodLanConfig) -> KenwoodBackend {
    let profile = if model.contains("990") {
        &KENWOOD_TS990S
    } else {
        &KENWOOD_TS890S
    };
    KenwoodBackend::new_lan(config, profile.clone())
}

/// Wszystko, co po nieudanym logowaniu widzi operator albo zostaje na dysku.
async fn everything_said(model: &str, pass: &str, echo: Echo) -> Vec<String> {
    let config = echoing_radio(model, pass, echo).await;
    let registry = FrameLogRegistry::default();
    registry.set_enabled(true);
    let rig = RigId::new("kns").unwrap();
    let (service, handle) = RigService::spawn_with_frame_log(
        rig.clone(),
        Box::new(backend(model, config.clone())),
        Duration::from_millis(50),
        registry.log_for(&rig),
    );
    let mut events = handle.subscribe_events();
    let actor = tokio::spawn(service.run());
    let mut said = Vec::new();
    for _ in 0..300 {
        if handle.snapshot().last_error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    said.push(
        handle
            .snapshot()
            .last_error
            .unwrap_or_else(|| panic!("{model} {echo:?}: login must fail")),
    );
    while let Ok(event) = events.try_recv() {
        said.push(format!("{event:?}"));
    }
    actor.abort();

    let probed = backend(model, config).probe().await;
    let error = probed.expect_err("login must fail");
    said.extend([error.to_string(), format!("{error:?}")]);

    let frames = registry.snapshot();
    let entries = &frames.rigs[0].entries;
    assert!(
        entries.iter().any(|entry| entry.text.contains("##CN1;")),
        "diagnostics must have been recording: {entries:?}"
    );
    said.extend(entries.iter().map(|entry| entry.text.clone()));
    said.append(&mut LOG.lock().unwrap());
    said
}

#[tokio::test]
async fn v160_kenwood_lan_login_never_leaves_the_socket() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let mut cases = Vec::new();
    for model in ["TS-890S", "TS-990S"] {
        cases.extend((0..=12).map(|n| (model, PASS, Echo::WithoutHead(n))));
        cases.extend([1, 3].map(|n| (model, PASS, Echo::WithoutTail(n))));
        cases.extend([2, 7, 16, 17].map(|n| (model, PASS, Echo::Split(n))));
        // Znak spoza ASCII: ramkę odrzuca dekoder, a jego błąd cytuje treść.
        cases.push((model, "tajne7ż", Echo::WithoutHead(0)));
        cases.push((model, "tajne7ż", Echo::WithoutHead(3)));
    }
    for (model, pass, echo) in cases {
        for text in everything_said(model, pass, echo).await {
            for secret in ["konto", "Qwe", "tajne", "jne7"] {
                assert!(
                    !text.contains(secret),
                    "{model} {echo:?}: {secret} in {text}"
                );
            }
        }
    }
}
