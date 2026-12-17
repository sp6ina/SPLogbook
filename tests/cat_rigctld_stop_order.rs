// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! PTT OFF musi dotrzeć do `rigctld`, zanim program zatrzyma ten proces.
//!
//! Bez radia i bez prawdziwego Hamlib: atrapa protokołu TCP odpowiada na polecenia, a proces
//! `rigctld` zastępuje skrypt, który tylko czeka.
#![cfg(unix)]

use splogbook::cat::config::{CatStationConfig, HamlibConfig, RigBackendConfig, RigConfig};
use splogbook::cat::routing::RigId;
use splogbook::cat::runtime::CatRuntime;
use splogbook::cat::supervisor::RigctldSupervisor;
use splogbook::core::database::LogDatabase;
use splogbook::core::prefix::PrefixMatcher;
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Stan atrapy: PTT oraz to, czy proces `rigctld` żył przy każdym odebranym `T 0`.
#[derive(Default)]
struct FakeRig {
    ptt: AtomicBool,
    rigctld_pid: AtomicU32,
    alive_at_ptt_off: Mutex<Vec<bool>>,
}

/// Proces zakończony, ale jeszcze nieodebrany (zombie), liczy się jako martwy.
fn process_alive(pid: u32) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&output.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

fn spawn_fake_rig() -> (u16, Arc<FakeRig>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let rig = Arc::new(FakeRig::default());
    let shared = Arc::clone(&rig);
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let rig = Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let reply = match line.trim() {
                        "f" => "7030000\n".to_string(),
                        "m" => "CW\n500\n".to_string(),
                        "l STRENGTH" => "-20\n".to_string(),
                        "s" => "0\nVFOA\n".to_string(),
                        "l RFPOWER" => "0.5\n".to_string(),
                        "t" => format!("{}\n", u8::from(rig.ptt.load(Ordering::SeqCst))),
                        "T 1" => {
                            rig.ptt.store(true, Ordering::SeqCst);
                            "RPRT 0\n".to_string()
                        }
                        "T 0" => {
                            let alive = process_alive(rig.rigctld_pid.load(Ordering::SeqCst));
                            rig.alive_at_ptt_off.lock().unwrap().push(alive);
                            rig.ptt.store(false, Ordering::SeqCst);
                            "RPRT 0\n".to_string()
                        }
                        _ => "RPRT 0\n".to_string(),
                    };
                    if writer.write_all(reply.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, rig)
}

fn station(port: u16) -> CatStationConfig {
    CatStationConfig {
        rigs: vec![RigConfig {
            id: RigId::new("hamlib-1").unwrap(),
            enabled: true,
            display_name: "Atrapa".to_string(),
            poll_interval_ms: 100,
            command_timeout_ms: 1500,
            backend: RigBackendConfig::Hamlib(HamlibConfig {
                host: "127.0.0.1".to_string(),
                port,
                auto_start_rigctld: false,
                rig_model: "1".to_string(),
                serial_port: String::new(),
                baud_rate: 9600,
                hamlib_source: "custom".to_string(),
                custom_rigctld_path: String::new(),
            }),
        }],
        ..CatStationConfig::default()
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timeout: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Testy idą po kolei: plik skryptu otwarty do zapisu w jednym teście nie może przejść do
/// procesu uruchamianego przez drugi (`ETXTBSY`).
static SERIAL: Mutex<()> = Mutex::new(());

/// Aplikacja w trakcie nadawania przez `rigctld` uruchomiony przez program.
fn transmitting_app(
    rt: &tokio::runtime::Runtime,
    dir: &std::path::Path,
) -> (SpLogApp, Arc<FakeRig>) {
    let (port, rig) = spawn_fake_rig();
    let script = dir.join("rigctld");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: dir.join("config.json"),
        active_db_path: dir.join("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        prefix_matcher: Arc::new(PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);

    let mut supervisor =
        RigctldSupervisor::new(port, 1, "", 9600, "custom", script.to_str().unwrap());
    supervisor.start().unwrap();
    rig.rigctld_pid
        .store(supervisor.pid().unwrap(), Ordering::SeqCst);
    app.cat.hamlib.rigctld_supervisor = Some(supervisor);

    let config = station(port);
    app.cat.runtime = rt.block_on(CatRuntime::start(&config)).unwrap();
    app.config.cat_station = Some(config);

    let rig_id = RigId::new("hamlib-1").unwrap();
    wait_until("PTT ON", || {
        let _ = rt.block_on(
            app.cat
                .runtime
                .request_tx_confirmed(rig_id.clone(), Duration::from_millis(1500)),
        );
        rig.ptt.load(Ordering::SeqCst)
    });
    rig.alive_at_ptt_off.lock().unwrap().clear();
    (app, rig)
}

fn assert_ptt_off_reached_a_live_rigctld(rig: &FakeRig) {
    wait_until("T 0", || !rig.alive_at_ptt_off.lock().unwrap().is_empty());
    assert!(
        rig.alive_at_ptt_off.lock().unwrap()[0],
        "PTT OFF wysłano dopiero po zatrzymaniu rigctld"
    );
    assert!(!rig.ptt.load(Ordering::SeqCst));
    let pid = rig.rigctld_pid.load(Ordering::SeqCst);
    wait_until("rigctld zatrzymany", || !process_alive(pid));
}

#[test]
fn disconnect_releases_ptt_before_stopping_rigctld() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, rig) = transmitting_app(&rt, dir.path());
    app.stop_cat_service();
    assert_ptt_off_reached_a_live_rigctld(&rig);
}

#[test]
fn restart_releases_ptt_before_stopping_rigctld() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, rig) = transmitting_app(&rt, dir.path());
    app.start_cat_service();
    assert_ptt_off_reached_a_live_rigctld(&rig);
}
