// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: program pokazuje to, co podało radio, a nie to, o co poprosił.
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radia szeregowe to atrapa z pamięcią
//! ustawień, `rigctld` i FLRig to serwery na `127.0.0.1:0`. Sterowniki są produkcyjne.

use splogbook::cat::backend::RigBackend;
use splogbook::cat::flrig::FlrigBackend;
use splogbook::cat::hamlib::HamlibBackend;
use splogbook::cat::rig::{RigCommand, RigState};
use splogbook::core::qso::log_mode_of_radio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::Instant;

#[path = "support/flrig_wire.rs"]
mod flrig_wire;
#[path = "support/radio_sim.rs"]
mod radio_sim;

use radio_sim::{ELECRAFT, HZ_A, KENWOOD, Model, SharedRadio, all_models, backend, lock, radio};

const BY_NAME: [Model; 3] = [Model::Ftdx10, Model::Ts590, Model::K3];

async fn connected(radio: &SharedRadio) -> Box<dyn RigBackend> {
    let mut backend = backend(radio);
    backend.connect().await.expect("connect");
    backend
}

/// Odczyty aż do ustalenia stanu: pierwszy może czekać na odpowiedzi.
async fn read(backend: &mut Box<dyn RigBackend>) -> RigState {
    for _ in 0..2 {
        backend.poll().await.expect("poll");
    }
    backend.poll().await.expect("poll")
}

fn set_mode(mode: &str) -> RigCommand {
    RigCommand::SetMode {
        mode: mode.to_string(),
        passband_hz: 0,
    }
}

// ---------------------------------------------------------------------------------------------
// Po połączeniu
// ---------------------------------------------------------------------------------------------

/// Radio na `LSB` z włączonym splitem i nikt niczego nie rusza: powiadomień nie ma, więc program
/// musi zapytać sam.
#[tokio::test(start_paused = true)]
async fn after_connecting_the_program_knows_mode_vfo_and_split() {
    for model in all_models() {
        let radio = radio(model);
        lock(&radio).split = true;
        let mut backend = connected(&radio).await;
        let state = read(&mut backend).await;
        assert_eq!(state.frequency_hz, HZ_A, "{model:?}");
        assert_eq!(state.mode, "LSB", "{model:?}");
        assert!(state.split_enabled, "{model:?}: split");
        assert_eq!(state.vfo, "VFOA", "{model:?}");
        assert_eq!(state.tx_vfo, "VFOB", "{model:?}");
        assert!(!state.ptt, "{model:?}");
        let sent = lock(&radio).frames.clone();
        assert!(
            !sent
                .iter()
                .any(|f| f.starts_with("TX1") || f == "TX;" && !lock(&radio).is_yaesu()),
            "{model:?}: {sent:?}"
        );
    }
}

/// Radio nie podaje emisji: program jej nie zna i nie wpisuje w jej miejsce `CW` ani `USB`.
#[tokio::test(start_paused = true)]
async fn an_unknown_mode_stays_unknown() {
    for model in all_models() {
        let radio = radio(model);
        lock(&radio).refuses = vec!["MD", "OM0", "IF"];
        let mut backend = connected(&radio).await;
        for _ in 0..4 {
            // Odmowa jednego pytania nie zrywa sesji, a kilka z rzędu wolno zgłosić.
            if let Ok(state) = backend.poll().await {
                assert_eq!(state.mode, "", "{model:?}");
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ustawienie jest wykonane dopiero wtedy, gdy radio je potwierdzi
// ---------------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_setting_the_radio_follows_is_done() {
    for model in all_models() {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        let hz = 7_100_000;
        let done = backend.execute(&RigCommand::SetFrequency(hz)).await;
        assert!(done.is_ok(), "{model:?}: {done:?}");
        let done = backend.execute(&set_mode("CW")).await;
        assert!(done.is_ok(), "{model:?}: {done:?}");
        let state = read(&mut backend).await;
        assert_eq!(
            (state.frequency_hz, log_mode_of_radio(&state.mode)),
            (hz, Some("CW")),
            "{model:?}"
        );
        assert_eq!(lock(&radio).receives_on(), (hz, '3'), "{model:?}");
    }
}

/// `?;` i stara wartość to błąd polecenia, a program dalej pokazuje to, co ma radio.
#[tokio::test(start_paused = true)]
async fn a_setting_the_radio_does_not_follow_is_an_error() {
    for model in all_models() {
        for refuses in [true, false] {
            let radio = radio(model);
            let mut backend = connected(&radio).await;
            read(&mut backend).await;
            let settings = [
                (RigCommand::SetFrequency(7_100_000), "FA0"),
                (
                    set_mode("CW"),
                    match model {
                        Model::Ts890 | Model::Ts990 => "OM03",
                        _ if lock(&radio).is_yaesu() => "MD03",
                        _ => "MD3",
                    },
                ),
            ];
            for (command, frame) in settings {
                if refuses {
                    lock(&radio).refuses = vec![frame];
                } else {
                    lock(&radio).ignores = vec![frame];
                }
                let done = backend.execute(&command).await;
                assert!(done.is_err(), "{model:?} {command:?}, refuses: {refuses}");
                let state = read(&mut backend).await;
                let shown = (state.frequency_hz, state.mode.as_str());
                assert_eq!(shown, (HZ_A, "LSB"), "{model:?} {command:?}");
            }
        }
    }
}

/// Odmowa należy do polecenia, na które przyszła: następne polecenie i następny odczyt są zdrowe.
#[tokio::test(start_paused = true)]
async fn a_refusal_belongs_to_its_own_command() {
    for model in all_models() {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = vec!["FA0"];
        let refused = backend.execute(&RigCommand::SetFrequency(7_100_000)).await;
        assert!(refused.is_err(), "{model:?}");
        let done = backend.execute(&set_mode("CW")).await;
        assert!(done.is_ok(), "{model:?}: {done:?}");
        let state = backend.poll().await;
        let mode = state.expect("the next reading").mode;
        // Yaesu podaje `CW-U`: tę samą emisję ze wstęgą.
        assert_eq!(log_mode_of_radio(&mode), Some("CW"), "{model:?}");
    }
}

/// RIT: radio, które go nie włączyło, nie pokazuje się w programie z włączonym RIT.
#[tokio::test(start_paused = true)]
async fn rit_follows_the_radio() {
    for model in BY_NAME {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        let done = backend.execute(&RigCommand::SetRit(150)).await;
        assert!(done.is_ok(), "{model:?}: {done:?}");
        assert_eq!(read(&mut backend).await.rit_hz, 150, "{model:?}");
        assert!(lock(&radio).rit && lock(&radio).offset == 150, "{model:?}");
        let done = backend.execute(&RigCommand::SetRit(0)).await;
        assert!(done.is_ok(), "{model:?}: {done:?}");
        lock(&radio).refuses = vec!["RT1"];
        let refused = backend.execute(&RigCommand::SetRit(200)).await;
        assert!(refused.is_err(), "{model:?}");
        lock(&radio).refuses.clear();
        assert_eq!(read(&mut backend).await.rit_hz, 0, "{model:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Radio, które milczy
// ---------------------------------------------------------------------------------------------

/// Radio wyłączone w trakcie pracy: odczyt przestaje się udawać w ciągu kilku sekund.
#[tokio::test(start_paused = true)]
async fn a_silent_radio_is_noticed() {
    for model in all_models() {
        for ai_echo in [true, false] {
            let radio = radio(model);
            lock(&radio).ai_echo = ai_echo;
            let mut backend = connected(&radio).await;
            read(&mut backend).await;
            lock(&radio).silent = true;
            let since = Instant::now();
            while backend.poll().await.is_ok() {
                assert!(since.elapsed() < Duration::from_secs(8), "{model:?}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

/// Radio, które nie podaje S-metra, jest zdrowe.
#[tokio::test(start_paused = true)]
async fn a_refused_meter_is_not_a_lost_radio() {
    for model in all_models() {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = vec!["SM"];
        for _ in 0..20 {
            let state = backend.poll().await;
            assert!(state.is_ok(), "{model:?}: {state:?}");
        }
    }
}

/// Kenwood bez powiadomień i bez `IF;` (`TS-890S`, `TS-990S`): zmiany na radiu widać.
#[tokio::test(start_paused = true)]
async fn without_notifications_every_value_is_read_again() {
    for model in [KENWOOD.as_slice(), ELECRAFT.as_slice()].concat() {
        let radio = radio(model);
        lock(&radio).refuses = vec!["AI2"];
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        {
            let mut radio = lock(&radio);
            radio.hz[0] = 7_020_000;
            radio.mode[0] = '3';
            radio.split = true;
        }
        let state = read(&mut backend).await;
        assert_eq!(state.frequency_hz, 7_020_000, "{model:?}");
        assert_eq!(state.mode, "CW", "{model:?}");
        assert!(state.split_enabled, "{model:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Hamlib i FLRig
// ---------------------------------------------------------------------------------------------

type Answer = fn(&str) -> &'static str;

/// `rigctld`, który odpowiada z tabeli.
async fn rigctld(answer: Answer) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if write
                        .write_all(answer(line.trim()).as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// Nieudany odczyt Hamlib to wartość nieznana, a nie `CW`, simplex ani `S1`.
#[tokio::test]
async fn failed_hamlib_readings_are_unknown() {
    let port = rigctld(|question| match question {
        "f" => "14074000\n",
        "t" => "0\n",
        _ => "RPRT -11\n",
    })
    .await;
    let mut backend = HamlibBackend::new("127.0.0.1", port);
    backend.connect().await.expect("connect");
    let state = backend.poll().await.expect("the frequency is known");
    assert_eq!(state.frequency_hz, 14_074_000);
    assert_eq!(state.mode, "", "mode");
    assert_eq!(state.tx_vfo, "", "split is not known");
    assert_eq!(state.s_meter_unit, "", "meter");
}

/// Test połączenia z radiem, które odpowiada błędem, nie kończy się sukcesem.
#[tokio::test]
async fn a_hamlib_probe_with_an_error_is_not_a_success() {
    let port = rigctld(|question| if question == "t" { "0\n" } else { "RPRT -5\n" }).await;
    let mut backend = HamlibBackend::new("127.0.0.1", port);
    let probe = backend.probe().await;
    assert!(
        !matches!(&probe, Ok(result) if result.reachable),
        "{probe:?}"
    );
}

/// FLRig z odpowiedzią `rig.get_vfo` podaną w teście.
async fn flrig(hz: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(0_u32));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut chunk = [0_u8; 1024];
                while let Ok(size @ 1..) = socket.read(&mut chunk).await {
                    request.extend_from_slice(&chunk[..size]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    if !text.contains("</methodCall>") {
                        continue;
                    }
                    request.clear();
                    *seen.lock().unwrap() += 1;
                    let value = if text.contains("rig.get_vfo") {
                        hz
                    } else if text.contains("rig.get_mode") {
                        "USB"
                    } else {
                        "0"
                    };
                    let body = if text.contains("rig.get_ptt") {
                        flrig_wire::documented_int_body(0)
                    } else {
                        format!(
                            "<?xml version=\"1.0\"?>\r\n<methodResponse><params><param>\r\n\t<value>{value}</value>\r\n</param></params></methodResponse>\r\n"
                        )
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nServer: XMLRPC\r\nContent-Type: text/xml\r\nContent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if socket.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// Ujemna, nieskończona i nieliczbowa częstotliwość z FLRig nie jest częstotliwością.
#[tokio::test]
async fn flrig_rejects_impossible_frequencies() {
    for hz in ["-14074000", "NaN", "inf", "1e300"] {
        let port = flrig(hz).await;
        let mut backend = FlrigBackend::new("127.0.0.1", port);
        let state = match backend.connect().await {
            Ok(()) => backend.poll().await,
            Err(error) => Err(error),
        };
        assert!(
            !matches!(&state, Ok(state) if state.frequency_hz != 0),
            "{hz}: {state:?}"
        );
    }
}
