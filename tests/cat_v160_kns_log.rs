// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5B (niezmiennik 5): konto i hasło KNS wpisane w ustawieniach nie trafiają do logu
//! programu ani do błędów. Radio-atrapa na `127.0.0.1` przyjmuje jedno hasło, a jedno z
//! odrzuconych logowań odsyła echem.
//!
//! Osobny plik, bo log programu jest jeden na proces (`cat_v160_secrets.rs` ma własny).

use splogbook::cat::frame_log::FrameLogRegistry;
use splogbook::cat::probe::RigProbeRunner;
use splogbook::cat::routing::RigId;
use splogbook::cat::runtime::CatRuntime;
use splogbook::cat::service::RigServiceState;
use splogbook::core::cat_config::{
    CatStationConfig, KenwoodBackendConfig, KenwoodTransportConfig, KnsLogin, KnsLogins,
    RigBackendConfig, RigConfig,
};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const USER: &str = "kontoQwe";
const PASS: &str = "tajne7Qz";
const WRONG: &str = "tajneXyz";
/// Na to hasło atrapa odsyła całe logowanie: błąd „nieznana odpowiedź” też nie może go podać.
const ECHOED: &str = "tajneEch";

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

async fn radio(utf16: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 512];
                while let Ok(n @ 1..) = socket.read(&mut buffer).await {
                    let bytes = buffer[..n]
                        .iter()
                        .filter(|b| !matches!(b, 0 | b'\r' | b'\n'));
                    let text: String = bytes.map(|b| *b as char).collect();
                    let mut reply = String::new();
                    for frame in text.split_inclusive(';') {
                        reply += &match frame {
                            "##CN;" => "##CN1;".to_string(),
                            login if login.starts_with("##ID") && login.contains(PASS) => {
                                "##ID1;".to_string()
                            }
                            login if login.starts_with("##ID") && login.contains(ECHOED) => {
                                login.to_string()
                            }
                            login if login.starts_with("##ID") => "##ID0;".to_string(),
                            "FA;" => "FA00014074000;".to_string(),
                            "ID;" => "ID024;".to_string(),
                            _ => "?;".to_string(),
                        };
                    }
                    let bytes = if utf16 {
                        reply.encode_utf16().flat_map(u16::to_le_bytes).collect()
                    } else {
                        reply.into_bytes()
                    };
                    if socket.write_all(&bytes).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

fn login(password: &str) -> KnsLogin {
    KnsLogin {
        account: USER.into(),
        password: password.into(),
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn v160_5b_the_kns_login_from_settings_is_not_in_the_log() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let id = RigId::new("kns").unwrap();
    for model in ["TS-890S", "TS-990S"] {
        let port = radio(model == "TS-990S").await;
        let rig = RigConfig {
            id: id.clone(),
            enabled: true,
            display_name: model.into(),
            poll_interval_ms: 50,
            command_timeout_ms: 2000,
            backend: RigBackendConfig::Kenwood(KenwoodBackendConfig {
                transport: KenwoodTransportConfig::Lan {
                    host: "127.0.0.1".into(),
                    port,
                },
                model: model.into(),
            }),
        };
        let station = CatStationConfig {
            rigs: vec![rig.clone()],
            ..CatStationConfig::default()
        };
        let mut said = Vec::new();
        for password in [WRONG, ECHOED, "tajne7ż"] {
            let refused = RigProbeRunner::probe_with_login(&rig, Some(&login(password))).await;
            let error = refused.expect_err("the radio refuses this password");
            said.extend([error.to_string(), format!("{error:?}")]);
        }

        let logins = KnsLogins::from([(id.clone(), login(WRONG))]);
        let registry = FrameLogRegistry::default();
        registry.set_enabled(true);
        let runtime = CatRuntime::start_with_logins(&station, logins, registry.clone()).await;
        let mut runtime = runtime.unwrap();
        until("the wrong password is refused", || {
            let snapshot = runtime.snapshot();
            let rig = snapshot.rigs.get(&id);
            rig.is_some_and(|rig| rig.login_problem.is_some())
        })
        .await;
        said.push(format!("{:?}", runtime.snapshot()));
        let right = login(PASS);
        runtime.reconnect_rig(&id, Some(&right)).await.unwrap();
        until("the right password works", || {
            let snapshot = runtime.snapshot();
            let rig = snapshot.rigs.get(&id);
            rig.is_some_and(|rig| rig.lifecycle == RigServiceState::Ready)
        })
        .await;
        said.push(format!(
            "{:?} {:?}",
            runtime.snapshot(),
            runtime.settings().1
        ));
        runtime.shutdown(Duration::from_secs(1)).await.unwrap();
        said.push(format!("{:?}", registry.snapshot()));

        let mut log = std::mem::take(&mut *LOG.lock().unwrap());
        assert!(!log.is_empty(), "the log must have been recording");
        said.append(&mut log);
        for text in said {
            for secret in ["tajne", "7Qz", "Xyz", "Ech"] {
                assert!(!text.contains(secret), "{model}: {secret} in {text}");
            }
        }
    }
}
