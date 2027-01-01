// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7C: stan, którego radio nie podało, pozostaje nieznany, a polecenia, które od niego
//! zależą, są odrzucane zamiast trafić na niewłaściwe VFO.
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radia to atrapy w pamięci i serwery na
//! `127.0.0.1:0`. Sterowniki są produkcyjne.

use futures_util::{SinkExt as _, StreamExt as _};
use splogbook::cat::backend::RigBackend;
use splogbook::cat::hamlib::HamlibBackend;
use splogbook::cat::native::icom::IcomCiVBackend;
use splogbook::cat::native::kenwood::{KenwoodBackend, KenwoodLanConfig};
use splogbook::cat::native::registry::{ICOM_IC905, KENWOOD_TS990S};
use splogbook::cat::native::transport::SerialConfig;
use splogbook::cat::native::yaesu::{YaesuBackend, models::create_custom_yaesu_profile};
use splogbook::cat::rig::{RigCommand, RigError, RigState};
use splogbook::cat::tci::TciBackend;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

#[path = "support/net_sim.rs"]
mod net_sim;
#[path = "support/radio_sim.rs"]
mod radio_sim;

use net_sim::connected;
use radio_sim::{HZ_A, HZ_B, Model, lock, radio};

/// Radia z poleceniem odczytu VFO odbiorczego.
const TELLS_VFO: [(Model, &str); 6] = [
    (Model::Ftdx101, "VS"),
    (Model::Ftdx10, "VS"),
    (Model::Ftdx3000, "VS"),
    (Model::Ts590, "FR"),
    (Model::Ts890, "FR"),
    (Model::Ts990, "CB"),
];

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

fn split(enabled: bool) -> RigCommand {
    RigCommand::SetSplit {
        enabled,
        tx_vfo: "VFOB".to_string(),
    }
}

/// Radio odbiera na VFO B, ale tego nie mówi: program nie podaje częstotliwości VFO A i niczego
/// nie przestawia. Gdy radio znów odpowie, wszystko wraca.
#[tokio::test(start_paused = true)]
async fn an_unread_vfo_is_unknown_and_nothing_is_set_by_guess() {
    for (model, question) in TELLS_VFO {
        let radio = radio(model);
        {
            let mut radio = lock(&radio);
            radio.on_b = true;
            radio.mode = ['1', '3'];
            // TS-590 podaje VFO także w `IF;`.
            radio.refuses = vec![question, "AI", "IF"];
        }
        let mut backend = connected(&radio).await;
        for _ in 0..3 {
            if let Ok(state) = backend.poll().await {
                assert_eq!(state.vfo, "", "{model:?}");
                assert_eq!(state.frequency_hz, 0, "{model:?}");
                assert_eq!(state.tx_frequency_hz, None, "{model:?}");
            }
        }
        for command in [
            RigCommand::SetFrequency(7_030_000),
            RigCommand::SetSplitFrequency(7_030_000),
            set_mode("USB"),
            split(true),
        ] {
            let result = backend.execute(&command).await;
            let Err(error) = result else {
                panic!("{model:?}: {command:?} was sent to an unknown VFO");
            };
            assert!(error.to_string().contains("VFO"), "{model:?}: {error}");
        }
        assert_eq!(lock(&radio).hz, [HZ_A, HZ_B], "{model:?}");
        assert_eq!(lock(&radio).mode, ['1', '3'], "{model:?}");

        lock(&radio).refuses = vec!["AI"];
        let state = read(&mut backend).await;
        assert_eq!((state.frequency_hz, state.vfo.as_str()), (HZ_B, "VFOB"));
        let tuned = backend.execute(&RigCommand::SetFrequency(7_030_000)).await;
        assert!(tuned.is_ok(), "{model:?}: {tuned:?}");
        assert_eq!(lock(&radio).hz, [HZ_A, 7_030_000], "{model:?}");
    }
}

/// Model spoza listy, który nie ma wyboru VFO (jak FT-891), stroi się dalej na VFO A.
#[tokio::test(start_paused = true)]
async fn a_model_without_a_vfo_question_is_still_tuned() {
    let (program, mut wire) = tokio::io::duplex(4096);
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&sent);
    tokio::spawn(async move {
        let mut hz = "FA014074000;".to_string();
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 256];
        while let Ok(size @ 1..) = wire.read(&mut chunk).await {
            buffer.extend_from_slice(&chunk[..size]);
            while let Some(end) = buffer.iter().position(|byte| *byte == b';') {
                let frame: Vec<u8> = buffer.drain(..=end).collect();
                let frame = String::from_utf8(frame).unwrap();
                log.lock().unwrap().push(frame.clone());
                let reply = match frame.as_str() {
                    "FA;" => hz.clone(),
                    "FB;" => "FB007074000;".to_string(),
                    "MD0;" => "MD02;".to_string(),
                    "TX;" => "TX0;".to_string(),
                    "ST;" => "ST0;".to_string(),
                    "FT;" => "FT0;".to_string(),
                    "SM0;" => "SM0100;".to_string(),
                    "AI1;" => String::new(),
                    set if set.starts_with("FA") => {
                        hz = set.to_string();
                        String::new()
                    }
                    _ => "?;".to_string(),
                };
                if wire.write_all(reply.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    });
    let profile = create_custom_yaesu_profile("FT-891", 38_400);
    let mut backend: Box<dyn RigBackend> = Box::new(YaesuBackend::with_stream(program, profile));
    backend.connect().await.expect("connect");
    assert_eq!(read(&mut backend).await.frequency_hz, 14_074_000);
    let tuned = backend.execute(&RigCommand::SetFrequency(7_030_000)).await;
    assert!(tuned.is_ok(), "{tuned:?}: {:?}", sent.lock().unwrap());
    assert_eq!(read(&mut backend).await.frequency_hz, 7_030_000);
}

/// Odmowa emisji odbioru w splicie: nadawanie nie zostaje z nową emisją przy starej odbioru, a
/// wyłączony split jest w treści błędu.
#[tokio::test(start_paused = true)]
async fn a_refused_mode_in_split_changes_neither_side() {
    for (model, refuses) in [
        (Model::Ftdx101, "MD03"),
        (Model::Ts990, "OM03"),
        (Model::Ftdx3000, "MD03"),
        (Model::Ts590, "MD3"),
        (Model::Ts890, "OM03"),
    ] {
        let radio = radio(model);
        lock(&radio).split = true;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = vec![refuses];
        let error = backend.execute(&set_mode("CW")).await;
        let error = error.expect_err("the radio refused the mode").to_string();
        let radio = lock(&radio);
        assert_eq!(radio.receives_on(), (HZ_A, '1'), "{model:?}");
        assert!(radio.split || error.contains("split"), "{model:?}: {error}");
        assert!(radio.split, "{model:?}: split comes back");
        assert_eq!(radio.transmits_on(), (HZ_B, '1'), "{model:?}");
    }
}

/// Gdy nadawania nie da się przywrócić, split jest wyłączony i operator się o tym dowiaduje.
#[tokio::test(start_paused = true)]
async fn a_split_that_cannot_be_restored_is_off_and_named() {
    for (model, refuses) in [
        (Model::Ftdx101, vec!["MD03", "MD11"]),
        (Model::Ts990, vec!["OM03", "OM11"]),
        (Model::Ts590, vec!["MD3", "FT1"]),
    ] {
        let radio = radio(model);
        lock(&radio).split = true;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = refuses;
        let error = backend.execute(&set_mode("CW")).await;
        let error = error.expect_err("the radio refused the mode").to_string();
        assert!(error.contains("split is now off"), "{model:?}: {error}");
        assert!(!lock(&radio).split, "{model:?}");
    }
}

/// `RU0150;` odrzucone: błąd wymienia polecenie, którego radio nie przyjęło.
#[tokio::test(start_paused = true)]
async fn a_refused_offset_is_named() {
    let radio = radio(Model::Ftdx101);
    let mut backend = connected(&radio).await;
    read(&mut backend).await;
    lock(&radio).refuses = vec!["RU"];
    let error = backend.execute(&RigCommand::SetRit(150)).await;
    let error = error.expect_err("refused").to_string();
    assert!(error.contains("RU0150;"), "{error}");
}

/// Nazwa, która nie wskazuje VFO A ani B, niczego nie przełącza i nie udaje sukcesu.
#[tokio::test]
async fn a_name_of_no_vfo_is_refused() {
    for model in [
        Model::Ftdx101,
        Model::Ts890,
        Model::K3,
        Model::Ic7300,
        Model::Tci,
        Model::Flrig,
    ] {
        let radio = radio(model);
        let on_b = !matches!(model, Model::K3 | Model::Tci);
        lock(&radio).on_b = on_b;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        for name in ["VFOC", "MEM", "VFO"] {
            let result = backend.execute(&RigCommand::SetVfo(name.to_string())).await;
            assert!(
                matches!(result, Err(RigError::Unsupported { .. })),
                "{model:?} {name}: {result:?}"
            );
        }
        assert_eq!(lock(&radio).on_b, on_b, "{model:?}");
    }
}

/// FLRig nie mówi, które VFO jest w użyciu: częstotliwość nadawania nie trafia na VFO odbioru.
#[tokio::test]
async fn flrig_without_the_vfo_in_use_refuses_split() {
    let radio = radio(Model::Flrig);
    lock(&radio).on_b = true;
    let mut backend = connected(&radio).await;
    read(&mut backend).await;
    lock(&radio).refuses = vec!["rig.get_AB"];
    let set = RigCommand::SetSplitFrequency(7_030_000);
    assert!(backend.execute(&set).await.is_err());
    assert!(backend.execute(&split(true)).await.is_err());
    assert_eq!(lock(&radio).hz, [HZ_A, HZ_B]);
    assert!(!lock(&radio).split);
    let tuned = backend.execute(&RigCommand::SetFrequency(7_030_000)).await;
    assert!(tuned.is_ok(), "tuning needs no VFO name: {tuned:?}");
}

/// Icom: pojedyncza odmowa odczytu splitu nie wyłącza go do końca sesji, a stary model po kilku
/// odmowach nie jest już pytany.
#[tokio::test]
async fn one_refused_split_reading_is_not_the_end() {
    let radio = radio(Model::Ic7300);
    lock(&radio).refuses = vec!["0F"];
    let mut backend = connected(&radio).await;
    assert_eq!(backend.poll().await.expect("poll").tx_vfo, "");
    lock(&radio).refuses.clear();
    lock(&radio).split = true;
    let state = backend.poll().await.expect("poll");
    assert!(state.split_enabled, "the second reading succeeded");
    assert_eq!(state.tx_frequency_hz, Some(HZ_B));
    // Radio, które już odpowiadało, przestało: split jest nieznany i wraca po odpowiedzi.
    lock(&radio).refuses = vec!["0F"];
    for _ in 0..3 {
        backend.poll().await.expect("poll");
    }
    let state = backend.poll().await.expect("poll");
    assert_eq!((state.split_known(), state.tx_frequency_hz), (false, None));
    lock(&radio).refuses.clear();
    assert!(backend.poll().await.expect("poll").split_enabled);

    let old = radio_sim::radio(Model::Ic706);
    let mut backend = connected(&old).await;
    for _ in 0..8 {
        backend.poll().await.expect("poll");
    }
    let asked = lock(&old).frames.len();
    for _ in 0..3 {
        backend.poll().await.expect("poll");
    }
    let asked = lock(&old).frames[asked..].join(" ");
    assert!(!asked.contains("0F"), "{asked}");
}

/// Magistrala IC-905: na każde pytanie o częstotliwość następna ramka z listy, potem ostatnia.
async fn ic905(frequencies: &[&[u8]]) -> IcomCiVBackend {
    let (program, wire) = tokio::io::duplex(4096);
    let answers: Vec<Vec<u8>> = frequencies.iter().map(|data| data.to_vec()).collect();
    tokio::spawn(serve_ic905(wire, answers));
    let mut backend = IcomCiVBackend::with_stream(
        program,
        SerialConfig::new("mem", 115_200),
        ICOM_IC905.clone(),
        None,
    );
    backend.connect().await.unwrap();
    backend
}

async fn serve_ic905(mut wire: DuplexStream, mut answers: Vec<Vec<u8>>) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 128];
    while let Ok(size @ 1..) = wire.read(&mut chunk).await {
        buffer.extend_from_slice(&chunk[..size]);
        while let Some(end) = buffer.iter().position(|byte| *byte == 0xFD) {
            let frame: Vec<u8> = buffer.drain(..=end).collect();
            let body = match &frame[4..frame.len() - 1] {
                [0x03] => {
                    let hz = if answers.len() > 1 {
                        answers.remove(0)
                    } else {
                        answers[0].clone()
                    };
                    [vec![0x03], hz].concat()
                }
                [0x04] => vec![0x04, 0x01, 0x01],
                [0x1C, 0x00] => vec![0x1C, 0x00, 0x00],
                _ => vec![0xFA],
            };
            let reply = [&[0xFE, 0xFE, frame[3], frame[2]][..], &body, &[0xFD]].concat();
            if wire.write_all(&reply).await.is_err() {
                return;
            }
        }
    }
}

const HZ_10430: [u8; 6] = [0x00, 0x00, 0x00, 0x30, 0x04, 0x01];

/// 10,430 GHz bez najstarszego bajtu wygląda jak 430 MHz. Prawdziwe przejście na 430 MHz
/// powtarza się w następnej odpowiedzi.
#[tokio::test]
async fn a_cut_10_ghz_frame_is_not_430_mhz() {
    let cut = &HZ_10430[..5];
    let mut backend = ic905(&[&HZ_10430, cut, &HZ_10430]).await;
    assert_eq!(backend.poll().await.unwrap().frequency_hz, 10_430_000_000);
    if let Ok(state) = backend.poll().await {
        assert_ne!(state.frequency_hz, 430_000_000);
    }
    assert_eq!(backend.poll().await.unwrap().frequency_hz, 10_430_000_000);

    let mut backend = ic905(&[cut, &HZ_10430]).await;
    if let Ok(state) = backend.poll().await {
        assert_ne!(state.frequency_hz, 430_000_000, "the first reading");
    }

    let mut backend = ic905(&[&HZ_10430, cut]).await;
    backend.poll().await.unwrap();
    assert_eq!(backend.poll().await.unwrap().frequency_hz, 430_000_000);
}

/// Górny kraniec pasma jest częstotliwością radia, a nie błędem.
#[tokio::test]
async fn the_upper_band_edges_are_read() {
    for (data, hz) in [
        ([0x00, 0x00, 0x00, 0x48, 0x01], 148_000_000),
        ([0x00, 0x00, 0x00, 0x50, 0x04], 450_000_000),
        ([0x00, 0x00, 0x00, 0x00, 0x13], 1_300_000_000),
        ([0x00, 0x00, 0x00, 0x50, 0x24], 2_450_000_000),
        ([0x00, 0x00, 0x00, 0x25, 0x59], 5_925_000_000),
    ] {
        let mut backend = ic905(&[&data]).await;
        let state = backend.poll().await;
        assert_eq!(state.map(|state| state.frequency_hz), Ok(hz));
    }
}

/// `rigctld` z podaną nazwą VFO w użyciu; zapisuje polecenia i pamięta VFO nadawcze.
async fn rigctld(
    vfo: &'static str,
    stays_on: Option<&'static str>,
) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&sent);
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut transmit: Option<String> = None;
        while let Ok(Some(line)) = lines.next_line().await {
            log.lock().unwrap().push(line.clone());
            let words: Vec<&str> = line.split_whitespace().collect();
            let reply = match words[..] {
                ["f" | "i"] => "14074000\n".to_string(),
                ["m"] => "USB\n2400\n".to_string(),
                ["v"] => format!("{vfo}\n"),
                ["t"] => "0\n".to_string(),
                ["s"] => match &transmit {
                    Some(name) => format!("1\n{name}\n"),
                    None => format!("0\n{vfo}\n"),
                },
                ["S", "1", name] => {
                    transmit = Some(stays_on.unwrap_or(name).to_string());
                    "RPRT 0\n".to_string()
                }
                ["S", "0", _] => {
                    transmit = None;
                    "RPRT 0\n".to_string()
                }
                ["X", ..] => "RPRT 0\n".to_string(),
                _ => "RPRT -11\n".to_string(),
            };
            if write.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    (port, sent)
}

/// Każda nazwa VFO w użyciu ma swoje drugie VFO. `SubA` to nie VFO B.
#[tokio::test]
async fn hamlib_split_goes_to_the_other_vfo_of_the_same_receiver() {
    for (receive, transmit, on_b) in [
        ("VFOA", "S 1 VFOB", false),
        ("VFOB", "S 1 VFOA", true),
        ("MainA", "S 1 VFOB", false),
        ("MainB", "S 1 VFOA", true),
        ("SubA", "S 1 SubB", false),
        ("SubB", "S 1 SubA", true),
    ] {
        let (port, sent) = rigctld(receive, None).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.expect("connect");
        let state = backend.poll().await.expect("poll");
        assert_eq!(state.on_vfo_b(), on_b, "{receive}");
        backend.execute(&split(true)).await.expect("split");
        let sent = sent.lock().unwrap();
        assert!(
            sent.iter().any(|line| line == transmit),
            "{receive}: {sent:?}"
        );
    }
}

/// `rigctld`, które zostawia nadawanie na VFO odbioru: to nie jest split i program to mówi.
#[tokio::test]
async fn hamlib_split_on_the_receiving_vfo_is_refused() {
    let (port, sent) = rigctld("SubA", Some("SubA")).await;
    let mut backend = HamlibBackend::new("127.0.0.1", port);
    backend.connect().await.expect("connect");
    assert!(backend.execute(&split(true)).await.is_err());
    let sent = sent.lock().unwrap();
    assert!(sent.iter().any(|line| line.starts_with("S 0")), "{sent:?}");
}

/// TS-990S w sieci (UTF-16) przez łącze z echem: własne `RX;` nie jest odpowiedzią radia.
#[tokio::test(start_paused = true)]
async fn a_utf16_echo_does_not_confirm_receive() {
    for obeys in [false, true] {
        let (program, wire) = tokio::io::duplex(4096);
        tokio::spawn(echoing_ts990(wire, obeys));
        let mut config = KenwoodLanConfig::new("127.0.0.1");
        config.model_id = Some("TS-990S".to_string());
        config.username = Some("test".to_string());
        config.password = Some("test".to_string());
        let mut backend = KenwoodBackend::with_lan_stream(program, config, KENWOOD_TS990S.clone());
        backend.connect().await.expect("connect");
        backend.poll().await.expect("poll");
        // Ten model nie ma odczytu PTT: o odbiorze mówi tylko ramka od radia.
        backend
            .execute(&RigCommand::SetPtt(false))
            .await
            .expect("sent");
        backend.verify_ptt().await.expect("link");
        assert_eq!(backend.ptt_reading_fresh(), obeys, "obeys {obeys}");
    }
}

async fn echoing_ts990(mut wire: DuplexStream, obeys: bool) {
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut text = String::new();
    let mut chunk = [0_u8; 512];
    while let Ok(size @ 1..) = wire.read(&mut chunk).await {
        let bytes = chunk[..size].iter().filter(|byte| **byte != 0);
        text.extend(bytes.map(|byte| char::from(*byte)));
        while let Some(end) = text.find(';') {
            let frame: String = text.drain(..=end).collect();
            let frame = frame.trim_start().to_string();
            let reply = match frame.as_str() {
                "##CN;" => "##CN1;",
                login if login.starts_with("##ID") => "##ID1;",
                "FA;" => "FA00014074000;",
                "FB;" => "FB00014074000;",
                "ID;" => "ID022;",
                "CB;" => "CB0;",
                "OM0;" => "OM02;",
                "TB;" => "TB0;",
                "SM0;" => "SM000015;",
                "AI2;" => "AI2;",
                "RX;" if obeys => "RX;",
                "RX;" => "",
                _ => "?;",
            };
            // Echo robi łącze za powitaniem sieciowym.
            let echo = if frame.starts_with("##") {
                Vec::new()
            } else {
                utf16(&frame)
            };
            let echo = [echo, utf16(reply)].concat();
            if wire.write_all(&echo).await.is_err() {
                return;
            }
        }
    }
}

/// Serwer TCI po ponownym uruchomieniu podaje samo przesunięcie RIT, bez włącznika: RIT z
/// poprzedniej sesji nie wraca.
#[tokio::test]
async fn tci_forgets_rit_of_the_previous_session() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for first in [true, false] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let on = if first {
                "rit_enable:0,true;xit_enable:0,true;"
            } else {
                ""
            };
            let text = format!(
                "vfo:0,0,7074000;modulation:0,CW;{on}rit_offset:0,150;xit_offset:0,90;ready;"
            );
            ws.send(Message::Text(text.into())).await.unwrap();
            while let Some(Ok(_)) = ws.next().await {}
        }
    });
    let mut backend = TciBackend::new("127.0.0.1", port);
    backend.connect().await.expect("connect");
    let state = backend.poll().await.expect("poll");
    assert_eq!((state.rit_hz, state.xit_hz), (150, 90));
    backend.disconnect().await;
    backend.connect().await.expect("connect again");
    let state = backend.poll().await.expect("poll");
    assert_eq!((state.rit_hz, state.xit_hz), (0, 0));
}

/// Jeden zły bajt z łącza kosztuje jeden odczyt, a nie całą sesję.
#[tokio::test(start_paused = true)]
async fn a_bad_byte_does_not_stop_the_readings() {
    for model in [Model::K3, Model::Ts890, Model::Ftdx101] {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).noise = Some(0xFF);
        let mut failed = 0;
        for _ in 0..6 {
            failed += usize::from(backend.poll().await.is_err());
        }
        assert!(failed <= 2, "{model:?}: {failed} failed readings");
        assert_eq!(backend.poll().await.expect("poll").frequency_hz, HZ_A);
    }
}

/// K3 podaje w `IF;` nowe RIT dopiero po chwili: to nie jest odmowa.
#[tokio::test(start_paused = true)]
async fn an_elecraft_that_settles_late_has_followed() {
    let radio = radio(Model::K3);
    let mut backend = connected(&radio).await;
    read(&mut backend).await;
    lock(&radio).late_offset = 2;
    let set = backend.execute(&RigCommand::SetRit(150)).await;
    assert!(set.is_ok(), "{set:?}");
    assert_eq!(read(&mut backend).await.rit_hz, 150);
}
