// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: FlexRadio — split na dwóch slice'ach, nieczytelne linie, slice bez
//! częstotliwości, bezczynne radio i model podany przez radio.
//!
//! **Zero sprzętu, zero RF.** Radio to serwer na `127.0.0.1:0`, który pamięta slice'y i
//! odpowiada statusem, jak SmartSDR (<https://github.com/flexradio/smartsdr-api-docs/wiki>).

use splogbook::cat::backend::RigBackend;
use splogbook::cat::native::flexradio::{FlexRadioBackend, FlexRadioConfig, FlexSliceId};
use splogbook::cat::rig::{RigCommand, RigError};
use splogbook::cat::routing::RigId;
use splogbook::cat::service::{RigService, RigServiceHandle, RigServiceState};
use splogbook::cat::tune::{CommandSink, SplitRequest, TuneProblem, TuneRequest, apply_tune};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const OURS: &str = "0123ABCD";
const FOREIGN: &str = "0FFFFFFF";

#[derive(Clone)]
struct Slice {
    mhz: f64,
    mode: String,
    tx: bool,
    active: bool,
    owner: &'static str,
}

fn slice(mhz: f64, mode: &str, tx: bool, owner: &'static str) -> Slice {
    Slice {
        mhz,
        mode: mode.to_string(),
        tx,
        active: tx,
        owner,
    }
}

#[derive(Default)]
struct Flex {
    model: &'static str,
    slices: BTreeMap<u32, Slice>,
    /// Polecenia w kolejności, bez numerów.
    sent: Vec<String>,
    /// Stan slice'ów po każdym poleceniu, które je zmienia.
    history: Vec<BTreeMap<u32, Slice>>,
    /// Polecenia zaczynające się tak dostają odmowę.
    refuses: Vec<&'static str>,
    /// Status wysłany po subskrypcji slice'ów zamiast pełnego.
    first_status: Option<Vec<u8>>,
    /// Po subskrypcjach radio nie odpowiada na nic.
    goes_silent: bool,
}

type SharedFlex = Arc<Mutex<Flex>>;

fn lock(flex: &SharedFlex) -> MutexGuard<'_, Flex> {
    flex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Flex {
    fn status(&self, id: u32) -> String {
        let s = &self.slices[&id];
        format!(
            "S{OURS}|slice {id} in_use=1 RF_frequency={:.6} mode={} filter_lo=100 filter_hi=2800 \
             tx={} active={} client_handle=0x{}\n",
            s.mhz,
            s.mode,
            u8::from(s.tx),
            u8::from(s.active),
            s.owner
        )
    }

    fn statuses(&self) -> String {
        self.slices.keys().map(|id| self.status(*id)).collect()
    }

    fn answer(&mut self, seq: &str, command: &str) -> Vec<u8> {
        self.sent.push(command.to_string());
        if self.refuses.iter().any(|start| command.starts_with(start)) {
            return format!("R{seq}|50000015|\n").into_bytes();
        }
        let words: Vec<&str> = command.split_whitespace().collect();
        let mut reply = format!("R{seq}|0|\n");
        match words[..] {
            ["info"] => reply = format!("R{seq}|0|model={} slice=4\n", self.model),
            ["sub", "slice", ..] => {
                if let Some(status) = &self.first_status {
                    return [reply.as_bytes(), status].concat();
                }
                reply += &self.statuses();
            }
            ["sub", "tx", ..] => {
                let _ = writeln!(reply, "S{OURS}|interlock state=READY");
            }
            ["slice", "tune", id, mhz] => {
                let id = id.parse().unwrap();
                self.slices.get_mut(&id).unwrap().mhz = mhz.parse().unwrap();
                reply += &self.status(id);
                self.history.push(self.slices.clone());
            }
            ["slice", "set", id, ref settings @ ..] => {
                let id = id.parse().unwrap();
                for (name, value) in settings.iter().filter_map(|s| s.split_once('=')) {
                    match name {
                        "mode" => self.slices.get_mut(&id).unwrap().mode = value.to_string(),
                        // Nieopisane w API; atrapa je przyjmuje, żeby test pokazał skutek.
                        "freq" => {
                            self.slices.get_mut(&id).unwrap().mhz = value.parse().unwrap();
                        }
                        "tx" => {
                            let owner = self.slices[&id].owner;
                            for (other, slice) in &mut self.slices {
                                if slice.owner == owner {
                                    slice.tx = *other == id;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                reply += &self.statuses();
                self.history.push(self.slices.clone());
            }
            _ => {}
        }
        reply.into_bytes()
    }
}

fn flex(slices: &[Slice]) -> SharedFlex {
    Arc::new(Mutex::new(Flex {
        model: "FLEX-6600",
        slices: (0..).zip(slices.iter().cloned()).collect(),
        ..Flex::default()
    }))
}

/// Serwer atrapy; zwraca ustawienia sterownika.
async fn serve(flex: &SharedFlex) -> FlexRadioConfig {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let flex = Arc::clone(flex);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let flex = Arc::clone(&flex);
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let hello = format!("V3.7.4\nH{OURS}\n");
                write.write_all(hello.as_bytes()).await.unwrap();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let (seq, command) = line[1..].split_once('|').unwrap();
                    let silent = {
                        let mut flex = lock(&flex);
                        let ready = flex.sent.iter().any(|c| c.starts_with("sub tx"));
                        if flex.goes_silent && ready {
                            flex.sent.push(command.to_string());
                            continue;
                        }
                        flex.answer(seq, command)
                    };
                    if write.write_all(&silent).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    FlexRadioConfig {
        host: "127.0.0.1".to_string(),
        port,
        ..FlexRadioConfig::default()
    }
}

async fn connect(flex: &SharedFlex, preferred: Option<u32>) -> FlexRadioBackend {
    let mut config = serve(flex).await;
    config.preferred_slice = preferred.map(FlexSliceId);
    let mut backend = FlexRadioBackend::new(config, None);
    backend.connect().await.expect("connect");
    backend.poll().await.expect("poll");
    lock(flex).sent.clear();
    backend
}

struct Program<'a>(&'a mut FlexRadioBackend);

impl CommandSink for Program<'_> {
    type Error = RigError;

    async fn execute(&mut self, command: RigCommand) -> Result<(), RigError> {
        self.0.execute(&command).await
    }

    fn is_unsupported(error: &RigError) -> bool {
        matches!(error, RigError::Unsupported { .. })
    }
}

fn spot_up_2() -> TuneRequest {
    TuneRequest {
        frequency_hz: 14_025_000,
        mode: Some(("CW".to_string(), 500)),
        split: SplitRequest::On(14_027_000),
    }
}

fn two_own() -> Vec<Slice> {
    vec![
        slice(14.2, "USB", true, OURS),
        slice(7.1, "LSB", false, OURS),
    ]
}

/// Spot „UP 2”: slice 0 odbiera, slice 1 nadaje; odbiór nie zmienia częstotliwości na nadawczą.
#[tokio::test]
async fn a_split_uses_a_second_slice_for_transmitting() {
    for preferred in [None, Some(0)] {
        let flex = flex(&two_own());
        let mut backend = connect(&flex, preferred).await;
        // Drugi raz: split z poprzedniej stacji jest jeszcze włączony.
        for old_split in [false, true] {
            if old_split {
                let mut flex = lock(&flex);
                flex.history.clear();
            }
            let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
            assert_eq!(outcome.problem, None, "{:?}", lock(&flex).sent);
            {
                let flex = lock(&flex);
                let (rx, tx) = (&flex.slices[&0], &flex.slices[&1]);
                assert_eq!((rx.mhz, rx.mode.as_str(), rx.tx), (14.025, "CW", false));
                assert_eq!((tx.mhz, tx.mode.as_str(), tx.tx), (14.027, "CW", true));
                for slices in &flex.history {
                    let moved = (slices[&0].mhz - 14.025).abs() < 1e-9;
                    if moved && slices[&1].tx {
                        assert!((slices[&1].mhz - 14.027).abs() < 1e-9, "{:?}", flex.sent);
                        assert_eq!(slices[&1].mode, "CW");
                    }
                }
            }
            let state = backend.poll().await.expect("poll");
            assert!(state.split_enabled);
            assert_eq!(state.frequency_hz, 14_025_000);
            assert_eq!(state.tx_frequency_hz, Some(14_027_000));
            // Następny spot na inną częstotliwość zaczyna od włączonego splitu.
            backend
                .execute(&RigCommand::SetFrequency(14_010_000))
                .await
                .expect("tune");
        }
        backend
            .execute(&RigCommand::SetSplit {
                enabled: false,
                tx_vfo: String::new(),
            })
            .await
            .expect("off");
        assert!(lock(&flex).slices[&0].tx);
        assert!(!backend.poll().await.expect("poll").split_enabled);
    }
}

/// `RD-1-MED-01`: w ustawieniach jest slice innego programu, a nadaje własny. Program nie wie,
/// gdzie odbiera, więc nie mówi, że split jest wyłączony, i nie przestraja radia.
#[tokio::test]
async fn v160_7c_a_split_that_cannot_be_judged_is_not_reported_as_off() {
    let flex = flex(&[
        slice(14.2, "USB", false, FOREIGN),
        slice(7.1, "LSB", true, OURS),
    ]);
    let mut backend = connect(&flex, Some(0)).await;
    let off = RigCommand::SetSplit {
        enabled: false,
        tx_vfo: "VFOB".to_string(),
    };
    let error = backend
        .execute(&off)
        .await
        .expect_err("not known to be off");
    assert!(error.to_string().contains("second slice"), "{error}");
    let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
    assert_eq!(outcome.problem, Some(TuneProblem::NotTuned));
    assert_eq!(lock(&flex).sent, Vec::<String>::new(), "nothing was sent");
}

/// Bez drugiego własnego slice'a split jest odrzucany z powodem, a cudzy slice zostaje
/// nietknięty.
#[tokio::test]
async fn a_split_never_touches_a_foreign_slice() {
    let alone = vec![slice(14.2, "USB", true, OURS)];
    let with_foreign = vec![
        slice(14.2, "USB", true, OURS),
        slice(7.1, "LSB", true, FOREIGN),
    ];
    for slices in [alone, with_foreign] {
        let flex = flex(&slices);
        let mut backend = connect(&flex, None).await;
        for command in [
            RigCommand::SetSplitFrequency(14_202_000),
            RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            },
        ] {
            let error = backend.execute(&command).await.expect_err("refused");
            assert!(error.to_string().contains("second slice"), "{error}");
        }
        assert_eq!(lock(&flex).sent, Vec::<String>::new(), "nothing was sent");
        let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
        assert!(outcome.frequency && outcome.mode, "still tuned");
        assert_eq!(outcome.problem, Some(TuneProblem::NoSecondSlice));
        let flex = lock(&flex);
        assert!(
            !flex.sent.iter().any(|c| c.contains(" 1 ")),
            "{:?}",
            flex.sent
        );
        assert!((flex.slices[&0].mhz - 14.025).abs() < 1e-9);
    }
}

/// Radio nie zmieniło emisji slice'a nadawania albo nie oddało nadajnika: split wyłączony.
#[tokio::test]
async fn a_split_that_the_radio_refuses_stays_off() {
    for refused in ["slice set 1 mode", "slice set 1 tx", "slice tune 1"] {
        let flex = flex(&two_own());
        lock(&flex).refuses = vec![refused];
        let mut backend = connect(&flex, None).await;
        let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
        assert_eq!(
            outcome.problem,
            Some(TuneProblem::SplitLeftOff),
            "{refused}"
        );
        assert!(!lock(&flex).slices[&1].tx, "{refused}");
        assert!(!backend.poll().await.expect("poll").split_enabled);
    }
}

/// Częstotliwość zmienia `slice tune`, filtr `filt`; innych nazw API nie opisuje. Szerokość 0
/// nie zmienia filtru.
#[tokio::test]
async fn only_documented_commands_are_sent() {
    let flex = flex(&two_own());
    let mut backend = connect(&flex, None).await;
    for passband_hz in [0, 500] {
        let mode = "CW".to_string();
        let command = RigCommand::SetMode { mode, passband_hz };
        backend.execute(&command).await.expect("mode");
        let sent = std::mem::take(&mut lock(&flex).sent);
        assert_eq!(sent[0], "slice set 0 mode=CW");
        let filter: Vec<_> = sent[1..].iter().map(String::as_str).collect();
        let expected: &[&str] = if passband_hz == 0 {
            &[]
        } else {
            &["filt 0 -250 250"]
        };
        assert_eq!(filter, expected);
    }
    for command in [
        RigCommand::SetFrequency(14_025_000),
        RigCommand::SetPassband(0),
    ] {
        backend.execute(&command).await.expect("command");
    }
    assert_eq!(lock(&flex).sent, ["slice tune 0 14.025000"]);
}

/// Pierwszy status slice'a bez częstotliwości albo z częstotliwością nieczytelną.
#[tokio::test]
async fn a_slice_without_a_frequency_is_unknown() {
    for fields in [
        "in_use=1 active=1 tx=1",
        "active=1 RF_frequency=0",
        "active=1 RF_frequency=bad",
    ] {
        let flex = flex(&two_own());
        let status = format!("S{OURS}|slice 0 {fields} client_handle=0x{OURS}\n");
        lock(&flex).first_status = Some(status.into_bytes());
        let mut backend = connect(&flex, None).await;
        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 0, "{fields}");
        assert_eq!(state.mode, "", "{fields}");
        assert_eq!(state.passband_hz, 0, "{fields}");
        // Złe pole nie gubi następnych.
        let slice = &backend.slices()[&FlexSliceId(0)];
        assert!(slice.active && slice.client_handle.as_deref() == Some(OURS));
    }
}

/// Nieczytelna linia nie zatrzymuje następnych, a `PTT OFF` dostaje swoje potwierdzenie.
#[tokio::test]
async fn an_unreadable_line_does_not_block_ptt_off() {
    let flex = flex(&two_own());
    let status = [
        &b"Rbad|0|\nS\xff\xfe|slice 0\n"[..],
        &vec![b'S'; 70_000],
        b"\n",
        lock(&flex).statuses().as_bytes(),
    ]
    .concat();
    lock(&flex).first_status = Some(status);
    let mut backend = connect(&flex, None).await;
    assert_eq!(backend.poll().await.expect("poll").frequency_hz, 14_200_000);
    backend
        .execute(&RigCommand::SetFrequency(14_100_000))
        .await
        .expect("answers are read");
}

async fn reached(handle: &RigServiceHandle, state: RigServiceState) {
    for _ in 0..500 {
        if handle.snapshot().lifecycle == state {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{state:?} not reached: {:?}", handle.snapshot().lifecycle);
}

/// Radio, które nic nie przysyła, bo nic się nie zmienia, jest połączone. Radio, które nie
/// odpowiada na `ping`, nie jest.
#[tokio::test]
async fn an_idle_radio_is_not_a_broken_link() {
    let flex = flex(&two_own());
    let config = serve(&flex).await;
    let backend = Box::new(FlexRadioBackend::new(config, None));
    let id = RigId::new("rig-1").unwrap();
    let interval = Duration::from_millis(100);
    let (service, handle) = RigService::spawn(id, backend, interval);
    let service = tokio::spawn(service.run());
    reached(&handle, RigServiceState::Ready).await;
    let quiet = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < quiet {
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(lock(&flex).sent.iter().any(|c| c == "ping"));

    lock(&flex).goes_silent = true;
    reached(&handle, RigServiceState::Degraded).await;
    service.abort();
}

/// W ustawieniach jest nadajnik, a radio przedstawia się jako odbiornik: PTT jest zablokowane
/// w usłudze i w sterowniku.
#[tokio::test]
async fn a_receiver_never_gets_ptt_whatever_the_settings_say() {
    let flex = flex(&two_own());
    lock(&flex).model = "FLEX-6700R";
    let config = serve(&flex).await;
    let mut backend = FlexRadioBackend::new(config.clone(), Some("FLEX-6400"));
    backend.connect().await.expect("connect");
    assert!(!backend.capabilities().ptt);
    let refused = backend.execute(&RigCommand::SetPtt(true)).await;
    assert!(
        matches!(refused, Err(RigError::Unsupported { .. })),
        "{refused:?}"
    );
    backend.disconnect().await;

    // Bez modelu w ustawieniach rozstrzyga radio, a wybrany odbiornik zostaje odbiornikiem.
    lock(&flex).model = "FLEX-6600";
    for (chosen, ptt) in [(None, true), (Some("FLEX-6700R"), false)] {
        let mut backend = FlexRadioBackend::new(config.clone(), chosen);
        backend.connect().await.expect("connect");
        assert_eq!(backend.capabilities().ptt, ptt, "{chosen:?}");
        backend.disconnect().await;
    }
    lock(&flex).model = "FLEX-6700R";

    let backend = Box::new(FlexRadioBackend::new(config, Some("FLEX-6400")));
    let id = RigId::new("rig-1").unwrap();
    let interval = Duration::from_millis(100);
    let (service, handle) = RigService::spawn(id, backend, interval);
    let service = tokio::spawn(service.run());
    reached(&handle, RigServiceState::Ready).await;
    assert!(!handle.snapshot().capabilities.ptt);
    service.abort();
    assert!(!lock(&flex).sent.iter().any(|c| c.starts_with("xmit")));
}
