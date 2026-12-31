// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Radio z [`super::radio_sim`] za protokołem Icom CI-V, TCI, FLRig i Hamlib (`v1.6.0` 7A).
//!
//! **Zero sprzętu, zero RF.** Icom to strumień w pamięci, pozostałe to serwery na
//! `127.0.0.1:0`. Kody emisji są takie jak w atrapie: `1` = LSB, `2` = USB, `3` = CW.

#![allow(dead_code)]

use super::radio_sim::{Model, SharedRadio, backend, lock};
use futures_util::{SinkExt, StreamExt};
use splogbook::cat::backend::RigBackend;
use splogbook::cat::flrig::FlrigBackend;
use splogbook::cat::hamlib::HamlibBackend;
use splogbook::cat::native::icom::IcomCiVBackend;
use splogbook::cat::native::registry::{ICOM_IC706MKIIG, ICOM_IC7300};
use splogbook::cat::native::transport::SerialConfig;
use splogbook::cat::tci::TciBackend;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

pub fn name_of(code: char) -> &'static str {
    match code {
        '1' => "LSB",
        '2' => "USB",
        _ => "CW",
    }
}

fn code_of(name: &str) -> char {
    match name.to_ascii_uppercase().as_str() {
        "LSB" => '1',
        "USB" => '2',
        _ => '3',
    }
}

/// Sterownik programu połączony z atrapą dowolnego modelu.
pub async fn connected(radio: &SharedRadio) -> Box<dyn RigBackend> {
    let model = lock(radio).model;
    let mut backend: Box<dyn RigBackend> = match model {
        Model::Ic7300 | Model::Ic706 => {
            let (program, wire) = tokio::io::duplex(4096);
            tokio::spawn(icom(wire, Arc::clone(radio)));
            let profile = if model == Model::Ic7300 {
                ICOM_IC7300.clone()
            } else {
                ICOM_IC706MKIIG.clone()
            };
            let config = SerialConfig::new("TEST_ICOM", 19_200);
            Box::new(IcomCiVBackend::with_stream(
                program,
                config,
                profile,
                Some(0x94),
            ))
        }
        Model::Tci | Model::Flrig | Model::Hamlib => {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let radio = Arc::clone(radio);
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let radio = Arc::clone(&radio);
                    tokio::spawn(async move {
                        match model {
                            Model::Tci => tci(socket, radio).await,
                            Model::Flrig => flrig(socket, radio).await,
                            _ => rigctld(socket, radio).await,
                        }
                    });
                }
            });
            match model {
                Model::Tci => Box::new(TciBackend::new("127.0.0.1", port)),
                Model::Flrig => Box::new(FlrigBackend::new("127.0.0.1", port)),
                _ => Box::new(HamlibBackend::new("127.0.0.1", port)),
            }
        }
        _ => backend(radio),
    };
    backend.connect().await.expect("connect");
    backend
}

fn refused(radio: &SharedRadio, frame: &str) -> bool {
    let mut radio = lock(radio);
    radio.frames.push(frame.to_string());
    radio.refuses.iter().any(|start| frame.starts_with(start))
}

// ---------------------------------------------------------------------------------------------
// Icom CI-V
// ---------------------------------------------------------------------------------------------

fn bcd(mut hz: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    for _ in 0..5 {
        let pair = u8::try_from(hz % 100).unwrap();
        bytes.push(pair / 10 * 16 + pair % 10);
        hz /= 100;
    }
    bytes
}

fn from_bcd(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |hz, byte| {
        hz * 100 + u64::from(byte / 16) * 10 + u64::from(byte % 16)
    })
}

fn civ_mode(code: char) -> u8 {
    match code {
        '1' => 0x00,
        '2' => 0x01,
        _ => 0x03,
    }
}

fn from_civ_mode(byte: u8) -> char {
    match byte {
        0x00 => '1',
        0x01 => '2',
        _ => '3',
    }
}

async fn icom(mut wire: DuplexStream, radio: SharedRadio) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 512];
    while let Ok(size @ 1..) = wire.read(&mut chunk).await {
        buffer.extend_from_slice(&chunk[..size]);
        while let Some(end) = buffer.iter().position(|byte| *byte == 0xFD) {
            let frame: Vec<u8> = buffer.drain(..=end).collect();
            let body = &frame[4..frame.len() - 1];
            let text: Vec<String> = body.iter().map(|byte| format!("{byte:02X}")).collect();
            let answer = if refused(&radio, &text.join(" ")) {
                None
            } else {
                let mut radio = lock(&radio);
                let answer = civ_answer(&mut radio, body);
                radio.remember();
                if answer.is_none() {
                    radio.unknown.push(text.join(" "));
                }
                answer
            };
            let mut reply = vec![0xFE, 0xFE, 0xE0, 0x94];
            reply.extend(answer.unwrap_or_else(|| vec![0xFA]));
            reply.push(0xFD);
            if wire.write_all(&reply).await.is_err() {
                return;
            }
        }
    }
}

fn civ_answer(radio: &mut super::radio_sim::Radio, body: &[u8]) -> Option<Vec<u8>> {
    let done = Some(vec![0xFB]);
    let rx = usize::from(radio.on_b);
    let modern = radio.model == Model::Ic7300;
    match body {
        [0x03] => Some([vec![0x03], bcd(radio.hz[rx])].concat()),
        [0x05, hz @ ..] => {
            radio.hz[rx] = from_bcd(hz);
            done
        }
        [0x04] => Some(vec![0x04, civ_mode(radio.mode[rx]), 0x01]),
        [0x06, mode, ..] => {
            radio.mode[rx] = from_civ_mode(*mode);
            done
        }
        [0x07, 0xB0] => {
            radio.swap_vfos();
            done
        }
        [0x07, vfo @ (0x00 | 0x01)] => {
            radio.on_b = *vfo == 1;
            done
        }
        [0x0F] if modern => Some(vec![0x0F, u8::from(radio.split)]),
        [0x0F, split @ (0x00 | 0x01)] => {
            radio.split = *split == 1;
            done
        }
        [0x14, 0x0A] => Some(vec![0x14, 0x0A, 0x01, 0x28]),
        [0x15, 0x02] => Some(vec![0x15, 0x02, 0x00, 0x50]),
        [0x1A, 0x06] => Some(vec![0x1A, 0x06, 0x00, 0x00]),
        [0x1A, 0x06, ..] => done,
        [0x1C, 0x00] => Some(vec![0x1C, 0x00, u8::from(radio.tx)]),
        [0x25, side @ (0x00 | 0x01)] if modern => {
            let hz = radio.hz[rx ^ usize::from(*side)];
            Some([vec![0x25, *side], bcd(hz)].concat())
        }
        [0x25, side @ (0x00 | 0x01), hz @ ..] => {
            radio.hz[rx ^ usize::from(*side)] = from_bcd(hz);
            done
        }
        [0x26, side @ (0x00 | 0x01)] if modern => {
            let mode = radio.mode[rx ^ usize::from(*side)];
            Some(vec![0x26, *side, civ_mode(mode), 0x00, 0x01])
        }
        [0x26, side @ (0x00 | 0x01), mode, ..] if modern => {
            radio.mode[rx ^ usize::from(*side)] = from_civ_mode(*mode);
            done
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// TCI: odbiornik na VFO A, nadajnik w splicie na VFO B, jedna emisja dla obu
// ---------------------------------------------------------------------------------------------

async fn tci(socket: TcpStream, radio: SharedRadio) {
    // Bez tego TCP wstrzymuje następne małe ramki do potwierdzenia poprzedniej.
    socket.set_nodelay(true).expect("nodelay");
    let mut ws = tokio_tungstenite::accept_async(socket).await.expect("ws");
    let greeting = {
        let radio = lock(&radio);
        format!(
            "protocol:ExpertSDR3,1.9;vfo:0,0,{};vfo:0,1,{};modulation:0,{};split_enable:0,{};trx:0,false;ready;",
            radio.hz[0],
            radio.hz[1],
            name_of(radio.mode[0]).to_lowercase(),
            radio.split
        )
    };
    if ws.send(Message::Text(greeting.into())).await.is_err() {
        return;
    }
    while let Some(Ok(message)) = ws.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        for command in text.split_terminator(';') {
            if refused(&radio, command) {
                continue;
            }
            let (name, arguments) = command.split_once(':').unwrap_or((command, ""));
            let arguments: Vec<&str> = arguments.split(',').collect();
            let known = {
                let mut radio = lock(&radio);
                let known = match (name, arguments.as_slice()) {
                    ("vfo", ["0", vfo, hz]) => {
                        radio.hz[usize::from(*vfo == "1")] = hz.parse().unwrap();
                        true
                    }
                    ("modulation", ["0", mode]) => {
                        radio.mode = [code_of(mode); 2];
                        true
                    }
                    ("split_enable", ["0", split]) => {
                        radio.split = *split == "true";
                        true
                    }
                    ("trx", ["0", tx, ..]) => {
                        radio.tx = *tx == "true";
                        true
                    }
                    _ => false,
                };
                radio.remember();
                known
            };
            // Serwer rozsyła każdą zmianę.
            let echo = Message::Text(format!("{command};").into());
            if known && ws.send(echo).await.is_err() {
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// FLRig
// ---------------------------------------------------------------------------------------------

async fn flrig(mut socket: TcpStream, radio: SharedRadio) {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    while let Ok(size @ 1..) = socket.read(&mut chunk).await {
        request.extend_from_slice(&chunk[..size]);
        let text = String::from_utf8_lossy(&request).into_owned();
        if !text.contains("</methodCall>") {
            continue;
        }
        request.clear();
        let between = |from: &str, to: &str| {
            let start = text.find(from)? + from.len();
            let end = start + text[start..].find(to)?;
            Some(text[start..end].to_string())
        };
        let method = between("<methodName>", "</methodName>").unwrap();
        let argument = between("<value>", "</value>").map(|value| {
            let value = value
                .split_once('>')
                .map_or(value.as_str(), |(_, rest)| rest);
            value.split('<').next().unwrap_or("").to_string()
        });
        let line = format!("{method} {}", argument.as_deref().unwrap_or(""));
        let answer = if refused(&radio, line.trim()) {
            Err(())
        } else {
            let mut radio = lock(&radio);
            let answer = flrig_answer(&mut radio, &method, argument.as_deref().unwrap_or(""));
            radio.remember();
            answer
        };
        let body = match answer {
            Ok(Some(value)) => format!(
                "<params><param>\r\n\t<value>{value}</value>\r\n</param></params>"
            ),
            Ok(None) => "<params><param>\r\n\t\r\n</param></params>".to_string(),
            Err(()) => "<fault>\r\n\t<value><struct><member><name>faultCode</name><value><i4>-1</i4></value></member><member><name>faultString</name><value>unknown method</value></member></struct></value>\r\n</fault>".to_string(),
        };
        let body =
            format!("<?xml version=\"1.0\"?>\r\n<methodResponse>{body}</methodResponse>\r\n");
        let reply = format!(
            "HTTP/1.1 200 OK\r\nServer: XMLRPC\r\nContent-Type: text/xml\r\nContent-length: {}\r\n\r\n{body}",
            body.len()
        );
        if socket.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// Zachowanie według `xml_server.cxx`: `rig.set_AB` pomija każdą nazwę poza `A` i `B`.
fn flrig_answer(
    radio: &mut super::radio_sim::Radio,
    method: &str,
    argument: &str,
) -> Result<Option<String>, ()> {
    let rx = usize::from(radio.on_b);
    let hz = || argument.split('.').next().unwrap_or("").parse::<u64>();
    Ok(match method {
        "rig.get_vfo" => Some(radio.hz[rx].to_string()),
        "rig.get_vfoA" => Some(radio.hz[0].to_string()),
        "rig.get_vfoB" => Some(radio.hz[1].to_string()),
        "rig.get_mode" => Some(name_of(radio.mode[rx]).to_string()),
        "rig.get_modeB" => Some(name_of(radio.mode[1]).to_string()),
        "rig.get_AB" => Some(if radio.on_b { "B" } else { "A" }.to_string()),
        "rig.get_split" => Some(format!("<int>{}</int>", u8::from(radio.split))),
        "rig.get_ptt" => Some(format!("<int>{}</int>", u8::from(radio.tx))),
        "rig.get_smeter" => Some("20".to_string()),
        "rig.set_vfo" => {
            radio.hz[rx] = hz().map_err(|_| ())?;
            None
        }
        "rig.set_vfoA" => {
            radio.hz[0] = hz().map_err(|_| ())?;
            None
        }
        "rig.set_vfoB" => {
            radio.hz[1] = hz().map_err(|_| ())?;
            None
        }
        "rig.set_mode" | "rig.set_modeB" => {
            let vfo = if method.ends_with('B') { 1 } else { rx };
            // Emisję spoza listy radia FLRig pomija i nie zwraca wtedy nic.
            matches!(argument, "LSB" | "USB" | "CW").then(|| {
                radio.mode[vfo] = code_of(argument);
                "<int>1</int>".to_string()
            })
        }
        "rig.set_AB" => {
            if matches!(argument, "A" | "B") {
                radio.on_b = argument == "B";
            } else {
                radio.unknown.push(format!("{method} {argument}"));
            }
            None
        }
        "rig.set_split" => {
            radio.split = argument == "1";
            None
        }
        _ => {
            radio.unknown.push(method.to_string());
            return Err(());
        }
    })
}

// ---------------------------------------------------------------------------------------------
// rigctld
// ---------------------------------------------------------------------------------------------

async fn rigctld(socket: TcpStream, radio: SharedRadio) {
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply = if refused(&radio, &line) {
            "RPRT -11\n".to_string()
        } else {
            let mut radio = lock(&radio);
            let reply = rigctld_answer(&mut radio, &line);
            radio.remember();
            reply
        };
        if writer.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// Zachowanie według `rig.c`: ustawienie częstotliwości albo emisji nadawania przy wyłączonym
/// splicie samo go włącza.
fn rigctld_answer(radio: &mut super::radio_sim::Radio, line: &str) -> String {
    let words: Vec<&str> = line.split_whitespace().collect();
    let rx = usize::from(radio.on_b);
    let vfo = |b: bool| if b { "VFOB" } else { "VFOA" };
    let done = "RPRT 0\n".to_string();
    match words.as_slice() {
        ["f"] => format!("{}\n", radio.hz[rx]),
        ["m"] => format!("{}\n2400\n", name_of(radio.mode[rx])),
        ["v"] => format!("{}\n", vfo(radio.on_b)),
        ["s"] => format!("{}\n{}\n", u8::from(radio.split), vfo(radio.tx_on_b())),
        ["i"] => format!("{}\n", radio.transmits_on().0),
        ["t"] => format!("{}\n", u8::from(radio.tx)),
        ["l", "STRENGTH"] => "-10\n".to_string(),
        ["l", "RFPOWER"] => "0.5\n".to_string(),
        ["F", hz] => {
            radio.hz[rx] = hz.parse().unwrap();
            done
        }
        ["M", mode, _] => {
            radio.mode[rx] = code_of(mode);
            done
        }
        ["V", name] => {
            radio.on_b = *name == "VFOB";
            done
        }
        ["S", "0", _] => {
            radio.split = false;
            done
        }
        ["S", "1", name] => {
            radio.split = (*name == "VFOB") != radio.on_b;
            done
        }
        ["\\set_split_freq", hz] => {
            radio.split = true;
            radio.hz[1 - rx] = hz.parse().unwrap();
            done
        }
        ["X", mode, _] => {
            radio.split = true;
            radio.mode[1 - rx] = code_of(mode);
            done
        }
        _ => {
            radio.unknown.push(line.to_string());
            "RPRT -4\n".to_string()
        }
    }
}
