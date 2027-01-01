// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: sesja proxy Hamlib odpowiada stanem swojego radia i ma granice.

use super::*;
use crate::cat::routing::RigTarget;
use crate::cat::test_support::scripted_station;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Serwer na wolnym porcie, przypisany do pierwszego radia.
fn proxy(
    runtime: &crate::cat::runtime::CatRuntime,
    rig: &crate::cat::routing::RigId,
) -> (Arc<HamlibProxyServer>, u16, Arc<RwLock<RigState>>) {
    let window = Arc::new(RwLock::new(RigState {
        frequency_hz: 14_025_000,
        ..RigState::default()
    }));
    let (server, _rx) = HamlibProxyServer::new(0, Arc::clone(&window));
    let server = Arc::new(server.with_runtime(runtime.clone(), rig.clone()));
    let listener = server.bind_listener().unwrap();
    let port = listener.local_addr().unwrap().port();
    let running = Arc::clone(&server);
    tokio::spawn(async move {
        let _ = running.run_on(listener).await;
    });
    (server, port, window)
}

struct Client(BufReader<TcpStream>);

impl Client {
    async fn connect(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        Self(BufReader::new(stream))
    }

    /// `None`: serwer zamknął połączenie.
    async fn ask(&mut self, command: &str) -> Option<String> {
        let line = format!("{command}\n");
        self.0.get_mut().write_all(line.as_bytes()).await.ok()?;
        let mut reply = String::new();
        let read = tokio::time::timeout(Duration::from_secs(5), self.0.read_line(&mut reply));
        match read.await.expect("a reply") {
            Ok(1..) => Some(reply.trim_end().to_string()),
            _ => None,
        }
    }
}

/// Program podłączony do pierwszego radia dalej widzi pierwsze radio, gdy operator wybierze
/// w oknie drugie, a jego polecenia nie zmieniają tego, co pokazuje okno.
#[tokio::test]
async fn v160_7a_a_session_reads_its_own_radio() {
    let (runtime, rigs) = scripted_station(&["rig-1", "rig-2"]).await;
    rigs[0].1.frequency_hz.store(7_074_000, Ordering::SeqCst);
    rigs[1].1.frequency_hz.store(28_074_000, Ordering::SeqCst);
    let (server, port, window) = proxy(&runtime, &rigs[0].0);
    let mut commands = server.cmd_sender.subscribe();
    runtime.set_active_rx(RigTarget::rig_only(rigs[1].0.clone()));
    window.write().unwrap().frequency_hz = 28_074_000;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut client = Client::connect(port).await;
    assert_eq!(client.ask("f").await.as_deref(), Some("7074000"));
    assert_eq!(client.ask("F 7030000").await.as_deref(), Some("RPRT 0"));
    assert_eq!(client.ask("f").await.as_deref(), Some("7030000"));
    assert_eq!(window.read().unwrap().frequency_hz, 28_074_000);
    assert!(commands.try_recv().is_err(), "the window shows rig-2");
    rigs[0].1.frequency_hz.store(7_031_000, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(client.ask("f").await.as_deref(), Some("7031000"));
}

/// `RD-1-MED-07`: dwa programy przy jednym radiu widzą to samo zaraz po poleceniu jednego z nich.
#[tokio::test]
async fn v160_7c_all_clients_of_a_radio_see_the_same_state() {
    let (runtime, rigs) = scripted_station(&["rig-1"]).await;
    let (_server, port, _window) = proxy(&runtime, &rigs[0].0);
    let mut first = Client::connect(port).await;
    let mut second = Client::connect(port).await;
    for hz in (7_010_000..7_030_000).step_by(1_000) {
        let set = format!("F {hz}");
        assert_eq!(first.ask(&set).await.as_deref(), Some("RPRT 0"));
        let read = second.ask("f").await;
        assert_eq!(read, Some(hz.to_string()), "the other program");
        // Nowsze polecenie drugiego programu wygrywa z wcześniejszym pierwszego.
        let set = format!("F {}", hz + 500);
        assert_eq!(second.ask(&set).await.as_deref(), Some("RPRT 0"));
        assert_eq!(first.ask("f").await, Some((hz + 500).to_string()));
    }
}

/// Nadmiarowe połączenia są zamykane, działające zostają, a po odejściu klienta jest miejsce.
#[tokio::test]
async fn v160_7a_the_proxy_has_a_limited_number_of_clients() {
    let (runtime, rigs) = scripted_station(&["rig-1"]).await;
    let (_server, port, _window) = proxy(&runtime, &rigs[0].0);
    let mut clients = Vec::new();
    for _ in 0..MAX_PROXY_CLIENTS {
        let mut client = Client::connect(port).await;
        assert!(client.ask("f").await.is_some());
        clients.push(client);
    }
    let mut extra = Client::connect(port).await;
    assert_eq!(extra.ask("f").await, None, "one client too many");
    for client in &mut clients {
        assert!(client.ask("f").await.is_some());
    }
    clients.pop();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(Client::connect(port).await.ask("f").await.is_some());
}

/// WSJT-X, który milczy między cyklami, zostaje podłączony; porzucone gniazdo nie.
#[tokio::test]
async fn v160_7a_a_quiet_client_stays_and_an_abandoned_one_goes() {
    let (runtime, rigs) = scripted_station(&["rig-1"]).await;
    let (client, server) = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).await.unwrap();
        (client, listener.accept().await.unwrap().0)
    };
    let (_stop, stop_rx) = watch::channel(false);
    let (commands, _) = broadcast::channel(4);
    let slot = Some(crate::cat::runtime::shared_runtime(runtime.clone()));
    let state = Arc::new(RwLock::new(RigState::default()));
    let rig = Some(rigs[0].0.clone());
    let session = tokio::spawn(handle_client(server, state, commands, stop_rx, rig, slot));
    let mut client = Client(BufReader::new(client));
    assert!(client.ask("f").await.is_some());
    tokio::time::pause();
    tokio::time::sleep(Duration::from_mins(5)).await;
    tokio::time::resume();
    assert!(!session.is_finished(), "five quiet minutes are normal");
    assert!(client.ask("t").await.is_some());
    tokio::time::pause();
    tokio::time::sleep(PROXY_IDLE_LIMIT + Duration::from_secs(5)).await;
    tokio::time::resume();
    assert!(session.is_finished(), "nobody uses this connection");
}

/// Klient, który pyta i nie czyta odpowiedzi, nie zatrzymuje sesji na zawsze: PTT wraca do RX.
#[tokio::test]
async fn v160_7a_a_client_that_reads_nothing_loses_its_ptt() {
    let (runtime, rigs) = scripted_station(&["rig-1"]).await;
    let (_server, port, _window) = proxy(&runtime, &rigs[0].0);
    let mut client = Client::connect(port).await;
    assert_eq!(client.ask("T 1").await.as_deref(), Some("RPRT 0"));
    let flood = "\\dump_state\n".repeat(200);
    let mut sent = 0;
    let stream = client.0.get_mut();
    while sent < 200_000 {
        let write = stream.write_all(flood.as_bytes());
        match tokio::time::timeout(Duration::from_millis(500), write).await {
            Ok(Ok(())) => sent += flood.len(),
            _ => break,
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while rigs[0].1.ptt_commands(false) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "PTT stays on");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest)).await;
}

/// `RD-1-LOW-01`: radio zajęte długim poleceniem jest dalej `Ready`, ale po 10 s jego ostatni
/// odczyt nie jest już odpowiedzią dla programu.
#[tokio::test(start_paused = true)]
async fn v160_7c_an_old_reading_of_a_busy_radio_is_no_answer() {
    let (runtime, rig, _log) =
        crate::cat::test_support::slow_cw_runtime(Duration::from_secs(60)).await;
    let (busy, id) = (runtime.clone(), rig.clone());
    let text = crate::cat::rig::RigCommand::SendCw("CQ".to_string());
    let sending = tokio::spawn(async move {
        busy.execute_cmd_for_rig(id, text, Duration::from_secs(90))
            .await
    });
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(rig_state(&runtime, Some(&rig)).frequency_hz, 14_074_000);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        runtime.snapshot().rigs[&rig].lifecycle,
        crate::cat::service::RigServiceState::Ready
    );
    assert_eq!(rig_state(&runtime, Some(&rig)).frequency_hz, 0);
    sending.abort();
}
