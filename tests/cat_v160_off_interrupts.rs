// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5A: `PTT OFF` przerywa odczyt, ale nie psuje rozmowy z radiem (`3.1`).
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radia to atrapy drutu: szeregowe na
//! strumieniu w pamięci (zegar sterowany), sieciowe na `127.0.0.1:0`. Sterowniki, aktor sesji,
//! hub i `CatRuntime` są produkcyjne.

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::flrig::FlrigBackend;
use splogbook::cat::frame_log::{FrameDirection, FrameLogRegistry};
use splogbook::cat::hamlib::HamlibBackend;
use splogbook::cat::hub::RigHub;
use splogbook::cat::native::elecraft::{ELECRAFT_K3_PROFILE, ElecraftBackend};
use splogbook::cat::native::flexradio::{FlexRadioBackend, FlexRadioConfig};
use splogbook::cat::native::icom::IcomCiVBackend;
use splogbook::cat::native::kenwood::KenwoodBackend;
use splogbook::cat::native::registry::{ICOM_IC7300, KENWOOD_TS590S, KENWOOD_TS890S, YAESU_FT891};
use splogbook::cat::native::transport::SerialConfig;
use splogbook::cat::native::yaesu::YaesuBackend;
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::{RigId, RigTarget};
use splogbook::cat::runtime::CatRuntime;
use splogbook::cat::service::{RigService, RigServiceState};
use splogbook::cat::tci::TciBackend;
use splogbook::cat::tx_arbiter::TxArbiterState;
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout};

#[path = "support/flrig_wire.rs"]
mod flrig_wire;
#[path = "support/kenwood_wire.rs"]
mod kenwood_wire;

const FIRST_HZ: u64 = 14_074_000;
const SECOND_HZ: u64 = 7_030_000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------------------------
// Radio na drucie: osiem protokołów, jedna atrapa
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proto {
    Kenwood,
    Yaesu,
    Elecraft,
    Icom,
    Hamlib,
    Flrig,
    Tci,
    Flex,
}

const SERIAL: [Proto; 4] = [Proto::Kenwood, Proto::Yaesu, Proto::Elecraft, Proto::Icom];
const NETWORK: [Proto; 4] = [Proto::Hamlib, Proto::Flrig, Proto::Tci, Proto::Flex];

/// Wysyła bajty do programu tym połączeniem, którym przyszło pytanie.
type Reply = Arc<dyn Fn(Vec<u8>) + Send + Sync>;

struct Sim {
    proto: Proto,
    transmitting: bool,
    /// `false`: radio przyjmuje OFF, ale dalej nadaje.
    obeys_off: bool,
    /// `false`: radio przyjmuje ON, ale nie nadaje.
    obeys_on: bool,
    /// Łącze szeregowe oddaje programowi każdą jego ramkę.
    echo: bool,
    /// Ramka wysłana przez radio tuż po ON (`true`) albo OFF, przed prawdziwą odpowiedzią.
    lie: Option<(bool, Vec<u8>)>,
    hz: u64,
    frames: Vec<String>,
    unknown: Vec<String>,
    /// Ile pytań jeszcze przepuścić, zanim odpowiedź zostanie wstrzymana.
    hold: Option<usize>,
    held: Option<(Reply, Vec<u8>)>,
    holding: Arc<Notify>,
    last_reply: Option<Reply>,
    /// Ile pytań jeszcze przepuścić, zanim radio zerwie łącze bez odpowiedzi.
    cut: Option<usize>,
    /// Łącze zerwane przez radio.
    closed: bool,
    /// `false`: radio przyjmuje połączenie, ale nie kończy powitania (TCI, SmartSDR).
    greets: bool,
}

type SharedSim = Arc<Mutex<Sim>>;

fn sim(proto: Proto) -> SharedSim {
    Arc::new(Mutex::new(Sim {
        proto,
        transmitting: false,
        obeys_off: true,
        obeys_on: true,
        echo: false,
        lie: None,
        hz: FIRST_HZ,
        frames: Vec::new(),
        unknown: Vec::new(),
        hold: None,
        held: None,
        holding: Arc::default(),
        last_reply: None,
        cut: None,
        closed: false,
        greets: true,
    }))
}

fn civ(body: &[u8]) -> Vec<u8> {
    [&[0xFE, 0xFE, 0xE0, 0x94][..], body, &[0xFD]].concat()
}

fn bcd(hz: u64) -> Vec<u8> {
    let digits = format!("{hz:010}").into_bytes();
    digits
        .rchunks(2)
        .map(|pair| (pair[0] - b'0') << 4 | (pair[1] - b'0'))
        .collect()
}

fn flrig_value(inner: &str) -> Vec<u8> {
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n<methodResponse><params><param>\r\n\t<value>{inner}</value>\r\n</param></params></methodResponse>\r\n"
    );
    http(&body)
}

fn http(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nServer: XMLRPC\r\nContent-Type: text/xml\r\nContent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

impl Sim {
    fn is_off(&self, frame: &str) -> bool {
        match self.proto {
            Proto::Kenwood | Proto::Elecraft => frame == "RX;",
            Proto::Yaesu => frame == "TX0;",
            Proto::Icom => frame.ends_with("1C0000FD"),
            Proto::Hamlib => frame == "T 0",
            Proto::Flrig => frame == "rig.set_ptt 0",
            Proto::Tci => frame == "trx:0,false;",
            Proto::Flex => frame.ends_with("|xmit 0"),
        }
    }

    fn is_on(&self, frame: &str) -> bool {
        match self.proto {
            Proto::Kenwood => frame.starts_with("TX") && frame.ends_with(';'),
            Proto::Elecraft => frame == "TX;",
            Proto::Yaesu => frame == "TX1;",
            Proto::Icom => frame.ends_with("1C0001FD"),
            Proto::Hamlib => frame.starts_with("T ") && frame != "T 0",
            Proto::Flrig => frame == "rig.set_ptt 1",
            Proto::Tci => frame.starts_with("trx:0,true"),
            Proto::Flex => frame.ends_with("|xmit 1"),
        }
    }

    /// Odpowiedź według dokumentacji protokołu; `None`: ramka, której radio nie zna.
    fn answer(&self, frame: &str) -> Option<Vec<u8>> {
        let tx = u8::from(self.transmitting);
        let hz = self.hz;
        let text = |s: String| Some(s.into_bytes());
        match self.proto {
            Proto::Kenwood => match frame {
                "ID;" => text("ID021;".into()),
                "FA;" => text(format!("FA{hz:011};")),
                "IF;" => text(kenwood_wire::documented_if_frame(
                    self.transmitting,
                    hz,
                    '2',
                )),
                "SM0;" => text("SM000015;".into()),
                "AI;" => text("AI0;".into()),
                // Bez Auto Information ustawienia nie mają odpowiedzi.
                "AI0;" | "AI2;" | "RX;" | "TX;" | "TX0;" => Some(Vec::new()),
                _ => None,
            },
            Proto::Yaesu => match frame {
                "ID;" => text("ID0650;".into()),
                "FA;" => text(format!("FA{hz:09};")),
                "MD0;" => text("MD02;".into()),
                "TX;" => text(format!("TX{tx};")),
                "ST;" => text("ST0;".into()),
                "SM0;" => text("SM0100;".into()),
                "IF;" => text("?;".into()),
                "AI0;" | "TX0;" | "TX1;" => Some(Vec::new()),
                _ => None,
            },
            Proto::Elecraft => match frame {
                "ID;" => text("ID017;".into()),
                "FA;" => text(format!("FA{hz:011};")),
                "MD;" => text("MD2;".into()),
                "TQ;" => text(format!("TQ{tx};")),
                "SM;" => text("SM0005;".into()),
                "PO;" => text("PO050;".into()),
                "OM;" => text("OMAP----------;".into()),
                "FT;" => text("FT0;".into()),
                "RX;" | "TX;" => Some(Vec::new()),
                _ if frame.starts_with("AI") => Some(Vec::new()),
                _ => None,
            },
            Proto::Icom => match frame.strip_prefix("FEFE94E0")? {
                "03FD" => Some(civ(&[&[0x03][..], &bcd(hz)].concat())),
                "04FD" => Some(civ(&[0x04, 0x01, 0x01])),
                "0FFD" => Some(civ(&[0x0F, 0x00])),
                "1A06FD" => Some(civ(&[0x1A, 0x06, 0x00, 0x00])),
                "1502FD" => Some(civ(&[0x15, 0x02, 0x01, 0x20])),
                "140AFD" => Some(civ(&[0x14, 0x0A, 0x01, 0x28])),
                "1C00FD" => Some(civ(&[0x1C, 0x00, tx])),
                "1C0000FD" | "1C0001FD" => Some(civ(&[0xFB])),
                _ => None,
            },
            Proto::Hamlib => match frame {
                "f" => text(format!("{hz}\n")),
                "m" => text("USB\n2400\n".into()),
                "l STRENGTH" => text("-20\n".into()),
                "v" => text("VFOA\n".into()),
                "s" => text("0\nVFOA\n".into()),
                "t" => text(format!("{tx}\n")),
                "l RFPOWER" => text("0.5\n".into()),
                _ if frame.starts_with("T ") => text("RPRT 0\n".into()),
                _ => None,
            },
            Proto::Flrig => match frame {
                "rig.get_vfo" => Some(flrig_value(&hz.to_string())),
                "rig.get_mode" => Some(flrig_value("USB")),
                "rig.get_smeter" => Some(flrig_value("50")),
                "rig.get_AB" => Some(flrig_value("A")),
                "rig.get_split" => Some(http(&flrig_wire::documented_int_body(0))),
                "rig.get_ptt" => Some(http(&flrig_wire::documented_int_body(i64::from(tx)))),
                "rig.set_ptt 0" | "rig.set_ptt 1" => Some(http(flrig_wire::DOCUMENTED_NIL_BODY)),
                _ => None,
            },
            Proto::Tci => frame
                .starts_with("trx:0,")
                .then(|| format!("trx:0,{};", self.transmitting).into_bytes()),
            Proto::Flex => {
                let (seq, command) = frame.strip_prefix('C')?.split_once('|')?;
                let status = if self.transmitting {
                    "state=TRANSMITTING tx_client_handle=0x0123ABCD"
                } else {
                    "state=READY"
                };
                text(match command {
                    "info" => format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"),
                    "sub slice all" => format!("R{seq}|0|\n{}", self.flex_slice()),
                    "xmit 0" | "xmit 1" => {
                        format!("R{seq}|0|\nS0123ABCD|interlock {status}\n")
                    }
                    _ => format!("R{seq}|0|\n"),
                })
            }
        }
    }

    fn on_the_wire(&self, frame: &str) -> Vec<u8> {
        if self.proto != Proto::Icom {
            return frame.as_bytes().to_vec();
        }
        let digits = frame.as_bytes().chunks(2);
        digits
            .map(|pair| u8::from_str_radix(&String::from_utf8_lossy(pair), 16).expect("hex"))
            .collect()
    }

    fn flex_slice(&self) -> String {
        let hz = self.hz;
        format!(
            "S0123ABCD|slice 0 in_use=1 active=1 tx=1 client_handle=0x0123ABCD mode=USB RF_frequency={}.{:06}\n",
            hz / 1_000_000,
            hz % 1_000_000
        )
    }

    fn receive(&mut self, frame: String, reply: &Reply) {
        self.last_reply = Some(Arc::clone(reply));
        let off = self.is_off(&frame);
        if off && self.obeys_off {
            self.transmitting = false;
        }
        let on = self.is_on(&frame);
        if on && self.obeys_on {
            self.transmitting = true;
        }
        if self.echo {
            reply(self.on_the_wire(&frame));
        }
        if let Some((when, bytes)) = self.lie.take() {
            if (when && on) || (!when && off) {
                reply(bytes);
            } else {
                self.lie = Some((when, bytes));
            }
        }
        let answer = self.answer(&frame);
        if answer.is_none() {
            self.unknown.push(frame.clone());
        }
        let answer = answer.unwrap_or_default();
        self.frames.push(frame);
        if self.cut == Some(0) {
            self.closed = true;
            return;
        }
        self.cut = self.cut.map(|left| left - 1);
        if self.hold == Some(0) && !off {
            self.hold = None;
            self.held = Some((Arc::clone(reply), answer));
            self.holding.notify_one();
            return;
        }
        self.hold = self.hold.map(|left| left.saturating_sub(1));
        // Spóźniona odpowiedź na przerwane pytanie przychodzi tuż przed odpowiedzią na OFF.
        if let Some((late, bytes)) = self.held.take() {
            late(bytes);
        }
        if !answer.is_empty() {
            reply(answer);
        }
    }

    /// Wyjmuje z bufora jedną kompletną ramkę.
    fn split(proto: Proto, buffer: &mut Vec<u8>) -> Option<String> {
        if proto == Proto::Flrig {
            let text = String::from_utf8_lossy(buffer).to_string();
            let head = text.find("\r\n\r\n")? + 4;
            let length: usize = text[..head]
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|value| value.trim().parse().expect("length"))
                })
                .unwrap_or(0);
            if buffer.len() < head + length {
                return None;
            }
            let body = text[head..head + length].to_string();
            buffer.drain(..head + length);
            let between = |open: &str, close: &str| {
                let from = body.find(open)? + open.len();
                Some(body[from..from + body[from..].find(close)?].to_string())
            };
            let method = between("<methodName>", "</methodName>").expect("method");
            return Some(
                match between("<i4>", "</i4>").or_else(|| between("<int>", "</int>")) {
                    Some(value) => format!("{method} {value}"),
                    None => method,
                },
            );
        }
        let end = match proto {
            Proto::Icom => 0xFD,
            Proto::Hamlib | Proto::Flex => b'\n',
            _ => b';',
        };
        let position = buffer.iter().position(|byte| *byte == end)?;
        let frame: Vec<u8> = buffer.drain(..=position).collect();
        Some(if proto == Proto::Icom {
            frame.iter().map(|byte| format!("{byte:02X}")).collect()
        } else {
            String::from_utf8_lossy(&frame)
                .trim_end_matches(['\n', '\r'])
                .to_string()
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Strumień w pamięci: zapis po jednym bajcie i zatrzymanie w dowolnym miejscu
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Wire {
    to_program: VecDeque<u8>,
    from_program: Vec<u8>,
    /// Ile bajtów wolno jeszcze zapisać; `None`: bez ograniczenia.
    budget: Option<usize>,
    stalled: Arc<Notify>,
    wakers: Vec<Waker>,
}

struct Line {
    wire: Arc<Mutex<Wire>>,
    sim: SharedSim,
    chunk: usize,
    /// Żyje tak długo, jak sterownik trzyma port.
    _port: Arc<()>,
}

impl AsyncRead for Line {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let mut wire = lock(&self.wire);
        if wire.to_program.is_empty() {
            if lock(&self.sim).closed {
                return Poll::Ready(Ok(()));
            }
            wire.wakers.push(cx.waker().clone());
            return Poll::Pending;
        }
        while out.remaining() > 0
            && let Some(byte) = wire.to_program.pop_front()
        {
            out.put_slice(&[byte]);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Line {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let mut frames = Vec::new();
        let size = {
            let mut wire = lock(&self.wire);
            if wire.budget == Some(0) {
                wire.stalled.notify_one();
                wire.wakers.push(cx.waker().clone());
                return Poll::Pending;
            }
            let size = data
                .len()
                .min(self.chunk)
                .min(wire.budget.unwrap_or(usize::MAX));
            wire.budget = wire.budget.map(|left| left - size);
            wire.from_program.extend_from_slice(&data[..size]);
            let proto = lock(&self.sim).proto;
            while let Some(frame) = Sim::split(proto, &mut wire.from_program) {
                frames.push(frame);
            }
            size
        };
        let wire = Arc::clone(&self.wire);
        let reply: Reply = Arc::new(move |bytes| {
            let mut wire = lock(&wire);
            wire.to_program.extend(bytes);
            wire.wakers.drain(..).for_each(Waker::wake);
        });
        for frame in frames {
            lock(&self.sim).receive(frame, &reply);
        }
        if lock(&self.sim).closed {
            lock(&self.wire).wakers.drain(..).for_each(Waker::wake);
        }
        Poll::Ready(Ok(size))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn line(sim: &SharedSim, chunk: usize) -> Line {
    Line {
        wire: Arc::default(),
        sim: Arc::clone(sim),
        chunk,
        _port: Arc::default(),
    }
}

fn kenwood(line: Line) -> KenwoodBackend {
    KenwoodBackend::with_stream(line, KENWOOD_TS590S.clone())
}

fn yaesu(line: Line) -> YaesuBackend {
    // Bez Auto Information odczyt zadaje wszystkie pytania, więc jest więcej kroków.
    let mut profile = YAESU_FT891.clone();
    profile.extended_capabilities.transceive_broadcast = false;
    YaesuBackend::with_stream(line, profile)
}

fn elecraft(line: Line) -> ElecraftBackend {
    ElecraftBackend::with_stream(line, ELECRAFT_K3_PROFILE.clone())
}

fn icom(line: Line) -> IcomCiVBackend {
    let config = SerialConfig::new("mem", 115_200);
    IcomCiVBackend::with_stream(line, config, ICOM_IC7300.clone(), Some(0x94))
}

fn serial_backend(sim: &SharedSim, chunk: usize) -> (Box<dyn RigBackend>, Arc<Mutex<Wire>>) {
    let line = line(sim, chunk);
    let wire = Arc::clone(&line.wire);
    let backend: Box<dyn RigBackend> = match lock(sim).proto {
        Proto::Kenwood => Box::new(kenwood(line)),
        Proto::Yaesu => Box::new(yaesu(line)),
        Proto::Elecraft => Box::new(elecraft(line)),
        Proto::Icom => Box::new(icom(line)),
        other => panic!("{other:?} is not a serial protocol"),
    };
    (backend, wire)
}

// ---------------------------------------------------------------------------------------------
// Serwer na 127.0.0.1 dla protokołów sieciowych
// ---------------------------------------------------------------------------------------------

async fn serve_stream(mut socket: TcpStream, sim: SharedSim) {
    let (send, mut outbox) = mpsc::unbounded_channel::<Vec<u8>>();
    let reply: Reply = Arc::new(move |bytes| {
        let _ = send.send(bytes);
    });
    let proto = lock(&sim).proto;
    if proto == Proto::Flex && lock(&sim).greets {
        reply(b"V3.7.4\nH0123ABCD\n".to_vec());
    }
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        tokio::select! {
            bytes = outbox.recv() => {
                if socket.write_all(&bytes.expect("reply")).await.is_err() {
                    return;
                }
            }
            read = socket.read(&mut chunk) => {
                match read {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
                while let Some(frame) = Sim::split(proto, &mut buffer) {
                    lock(&sim).receive(frame, &reply);
                }
                if lock(&sim).closed {
                    return;
                }
            }
        }
    }
}

async fn serve_tci(socket: TcpStream, sim: SharedSim) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let mut ws = tokio_tungstenite::accept_async(socket).await.expect("ws");
    let (send, mut outbox) = mpsc::unbounded_channel::<Vec<u8>>();
    let reply: Reply = Arc::new(move |bytes| {
        let _ = send.send(bytes);
    });
    let (hz, greets) = {
        let radio = lock(&sim);
        (radio.hz, radio.greets)
    };
    let ready = if greets { "ready;" } else { "" };
    reply(format!("vfo:0,0,{hz};modulation:0,USB;trx:0,false;{ready}").into_bytes());
    lock(&sim).last_reply = Some(Arc::clone(&reply));
    loop {
        tokio::select! {
            bytes = outbox.recv() => {
                let text = String::from_utf8(bytes.expect("reply")).unwrap();
                if ws.send(Message::Text(text.into())).await.is_err() {
                    return;
                }
            }
            message = ws.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    lock(&sim).receive(text.to_string(), &reply);
                }
                Some(Ok(_)) => {}
                _ => return,
            }
        }
    }
}

async fn network_backend(sim: &SharedSim) -> Box<dyn RigBackend> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    serve(listener, sim);
    network_client(lock(sim).proto, port)
}

fn serve(listener: TcpListener, sim: &SharedSim) {
    let proto = lock(sim).proto;
    let radio = Arc::clone(sim);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            socket.set_nodelay(true).unwrap();
            if proto == Proto::Tci {
                tokio::spawn(serve_tci(socket, Arc::clone(&radio)));
            } else {
                tokio::spawn(serve_stream(socket, Arc::clone(&radio)));
            }
        }
    });
}

fn network_client(proto: Proto, port: u16) -> Box<dyn RigBackend> {
    match proto {
        Proto::Hamlib => Box::new(HamlibBackend::new("127.0.0.1", port)),
        Proto::Flrig => Box::new(FlrigBackend::new("127.0.0.1", port)),
        Proto::Tci => Box::new(TciBackend::new("127.0.0.1", port)),
        Proto::Flex => Box::new(FlexRadioBackend::new(
            FlexRadioConfig {
                host: "127.0.0.1".to_string(),
                port,
                ..Default::default()
            },
            Some("FLEX-6600"),
        )),
        other => panic!("{other:?} is not a network protocol"),
    }
}

async fn connected(proto: Proto) -> (Box<dyn RigBackend>, SharedSim) {
    let sim = sim(proto);
    let mut backend = if SERIAL.contains(&proto) {
        serial_backend(&sim, usize::MAX).0
    } else {
        network_backend(&sim).await
    };
    backend.connect().await.expect("connect");
    let state = backend.poll().await.expect("first poll");
    assert_eq!(state.frequency_hz, FIRST_HZ, "{proto:?}");
    (backend, sim)
}

async fn set_ptt(backend: &mut Box<dyn RigBackend>, on: bool) -> Result<(), RigError> {
    timeout(
        Duration::from_millis(1500),
        backend.execute(&RigCommand::SetPtt(on)),
    )
    .await
    .unwrap_or(Err(RigError::NotConnected))
}

/// Czy program ma dowód, że radio odbiera: świeży odczyt wykonany po OFF.
async fn receive_is_proven(backend: &mut Box<dyn RigBackend>) -> bool {
    let read = timeout(Duration::from_millis(500), backend.verify_ptt()).await;
    matches!(read, Ok(Ok(state)) if !state.ptt) && backend.ptt_reading_fresh()
}

/// Jedna pozycja tabeli: odczyt przerwany po pytaniu numer `step`.
async fn interrupted_poll(proto: Proto, step: usize, questions: usize, obeys_off: bool) {
    let context = format!("{proto:?}, question {step}, obeys OFF: {obeys_off}");
    let (mut backend, sim) = connected(proto).await;
    set_ptt(&mut backend, true).await.expect("TX on the double");
    let holding = {
        let mut radio = lock(&sim);
        radio.obeys_off = obeys_off;
        // Groźniejszy przypadek: spóźniona odpowiedź mówi „RX”, a radio nadaje.
        radio.transmitting = obeys_off;
        radio.hold = (questions > 0).then_some(step);
        Arc::clone(&radio.holding)
    };
    let interrupt = async {
        if questions > 0 {
            holding.notified().await;
        } else {
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
    };
    tokio::select! {
        biased;
        () = interrupt => {}
        result = backend.poll() => {
            // Moc jest czytana tylko w czasie nadawania: tego pytania nie ma, gdy radio odbiera.
            let only_on_air = !obeys_off && step + 1 == questions;
            assert!(questions == 0 || only_on_air, "{context}: {result:?}");
            if only_on_air {
                return;
            }
        }
    }
    let mark = {
        let mut radio = lock(&sim);
        radio.transmitting = true;
        radio.hz = SECOND_HZ;
        radio.frames.len()
    };

    let sent = set_ptt(&mut backend, false).await;
    let proven = sent.is_ok() && receive_is_proven(&mut backend).await;
    let frames = lock(&sim).frames[mark..].to_vec();
    assert!(
        lock(&sim).is_off(&frames[0]),
        "{context}: OFF is not next: {frames:?}"
    );
    if !obeys_off {
        assert!(!proven, "{context}: late answer proved receive: {frames:?}");
        return;
    }
    let off = frames.iter().filter(|f| lock(&sim).is_off(f)).count();
    // Hamlib: `T 0` starym gniazdem (natychmiast) i `T 0` na nowym (potwierdzenie).
    let expected = if proto == Proto::Hamlib { 2 } else { 1 };
    assert_eq!(off, expected, "{context}: {frames:?}");
    assert!(proven, "{context}: {sent:?} {frames:?}");
    assert!(!lock(&sim).transmitting, "{context}");

    if questions == 0 {
        // Protokół bez pytań: radio samo ogłasza zmianę częstotliwości.
        let (reply, news) = {
            let radio = lock(&sim);
            let news = match proto {
                Proto::Tci => format!("vfo:0,0,{SECOND_HZ};"),
                _ => radio.flex_slice(),
            };
            (radio.last_reply.clone().unwrap(), news)
        };
        reply(news.into_bytes());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let state = backend.poll().await.expect("poll after OFF");
    assert_eq!(state.frequency_hz, SECOND_HZ, "{context}: shifted answers");
    assert!(!state.ptt, "{context}");
    assert!(
        lock(&sim).unknown.is_empty(),
        "{context}: {:?}",
        lock(&sim).unknown
    );
}

async fn table(proto: Proto) {
    let (mut backend, sim) = connected(proto).await;
    set_ptt(&mut backend, true).await.expect("TX on the double");
    let before = lock(&sim).frames.len();
    backend.poll().await.expect("whole poll");
    let questions = lock(&sim).frames.len() - before;
    drop(backend);
    for step in 0..questions.max(1) {
        interrupted_poll(proto, step, questions, true).await;
        // TCI i SmartSDR nie mają pytania o PTT, więc nie ma też spóźnionej odpowiedzi.
        if questions > 0 {
            interrupted_poll(proto, step, questions, false).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn v160_interrupted_poll_table_for_serial_protocols() {
    for proto in SERIAL {
        table(proto).await;
    }
}

#[tokio::test]
async fn v160_interrupted_poll_table_for_network_protocols() {
    for proto in NETWORK {
        table(proto).await;
    }
}

/// Ustalenie J: zapis przerwany po dowolnym bajcie. Na łączu są tylko całe, znane ramki,
/// a OFF dochodzi dokładnie raz.
#[tokio::test(start_paused = true)]
async fn v160_write_interrupted_at_any_byte_never_corrupts_the_next_frame() {
    for proto in SERIAL {
        for command in [None, Some(RigCommand::SetPtt(true))] {
            let mut cut = 0;
            loop {
                let sim = sim(proto);
                let (mut backend, wire) = serial_backend(&sim, 1);
                backend.connect().await.expect("connect");
                backend.poll().await.expect("poll");
                if command.is_none() {
                    set_ptt(&mut backend, true).await.expect("TX on the double");
                }
                let stalled = {
                    let mut wire = lock(&wire);
                    wire.budget = Some(cut);
                    Arc::clone(&wire.stalled)
                };
                let work = async {
                    match &command {
                        Some(command) => backend.execute(command).await,
                        None => backend.poll().await.map(|_| ()),
                    }
                };
                let finished = tokio::select! {
                    biased;
                    () = stalled.notified() => false,
                    _ = work => true,
                };
                if finished {
                    break;
                }
                let mark = lock(&sim).frames.len();
                {
                    let mut wire = lock(&wire);
                    wire.budget = None;
                    wire.wakers.drain(..).for_each(Waker::wake);
                }
                let context = format!("{proto:?}, {command:?}, cut after {cut} bytes");
                let sent = set_ptt(&mut backend, false).await;
                let proven = receive_is_proven(&mut backend).await;
                let radio = lock(&sim);
                let frames = &radio.frames[mark..];
                assert!(radio.unknown.is_empty(), "{context}: {:?}", radio.unknown);
                let off = frames.iter().filter(|f| radio.is_off(f)).count();
                assert_eq!(off, 1, "{context}: {frames:?}");
                let position = frames.iter().position(|f| radio.is_off(f)).unwrap();
                assert!(position <= 1, "{context}: {frames:?}");
                assert!(sent.is_ok() && proven, "{context}: {sent:?} {frames:?}");
                assert!(!radio.transmitting, "{context}");
                cut += 1;
            }
            assert!(cut >= 3, "{proto:?}: the write was never interrupted");
        }
    }
}

/// Krótkie potwierdzenie: po OFF jest co najwyżej jedno pytanie, i to o PTT.
#[tokio::test(start_paused = true)]
async fn v160_verification_reads_only_ptt() {
    for (proto, question) in [
        (Proto::Kenwood, "IF;"),
        (Proto::Yaesu, "TX;"),
        (Proto::Elecraft, "TQ;"),
        (Proto::Icom, "FEFE94E01C00FD"),
    ] {
        let (mut backend, sim) = connected(proto).await;
        let mark = lock(&sim).frames.len();
        assert!(receive_is_proven(&mut backend).await, "{proto:?}");
        assert_eq!(lock(&sim).frames[mark..], [question], "{proto:?}");
        assert_eq!(
            backend.verify_ptt().await.unwrap().frequency_hz,
            FIRST_HZ,
            "{proto:?}"
        );
    }
}

#[tokio::test]
async fn v160_verification_reads_only_ptt_over_the_network() {
    for (proto, question) in [(Proto::Hamlib, "t"), (Proto::Flrig, "rig.get_ptt")] {
        let (mut backend, sim) = connected(proto).await;
        let mark = lock(&sim).frames.len();
        assert!(receive_is_proven(&mut backend).await, "{proto:?}");
        assert_eq!(lock(&sim).frames[mark..], [question], "{proto:?}");
        let state = backend.verify_ptt().await.unwrap();
        assert_eq!(state.frequency_hz, FIRST_HZ, "{proto:?}");
    }
}

/// Status `SmartSDR` przecięty w połowie linii nie ginie razem z przerwanym odczytem.
#[tokio::test]
async fn v160_interrupted_smartsdr_read_keeps_a_half_of_a_line() {
    let (mut backend, sim) = connected(Proto::Flex).await;
    lock(&sim).hz = SECOND_HZ;
    let (reply, line) = {
        let radio = lock(&sim);
        (radio.last_reply.clone().unwrap(), radio.flex_slice())
    };
    let (first, second) = line.split_at(line.len() / 2);
    reply(first.as_bytes().to_vec());
    let _ = timeout(Duration::from_millis(30), backend.poll()).await;
    reply(second.as_bytes().to_vec());
    tokio::time::sleep(Duration::from_millis(20)).await;
    let state = backend.poll().await.unwrap();
    assert_eq!(state.frequency_hz, SECOND_HZ);
}

// ---------------------------------------------------------------------------------------------
// Aktor sesji (ustalenie B)
// ---------------------------------------------------------------------------------------------

/// Co w atrapie właśnie nie odpowiada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stuck {
    Nothing,
    Poll,
    Command,
    Connect,
}

struct ActorRig {
    log: Vec<(Instant, &'static str)>,
    stuck: Stuck,
    link: bool,
    /// Sterownik umie wysłać OFF bez gotowej sesji (jak Hamlib i TCI).
    sends_offline: bool,
    transmitting: bool,
    entered: Arc<Notify>,
}

struct ActorBackend(Arc<Mutex<ActorRig>>);

impl ActorBackend {
    async fn step(&self, name: &'static str, stuck: Stuck) {
        let (hangs, entered) = {
            let mut rig = lock(&self.0);
            rig.log.push((Instant::now(), name));
            (rig.stuck == stuck, Arc::clone(&rig.entered))
        };
        if hangs {
            entered.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

impl RigBackend for ActorBackend {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            self.step("connect", Stuck::Connect).await;
            lock(&self.0).link = true;
            Ok(())
        })
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        lock(&self.0).log.push((Instant::now(), "disconnect"));
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.step("poll", Stuck::Poll).await;
            let rig = lock(&self.0);
            if !rig.link {
                return Err(RigError::NotConnected);
            }
            Ok(RigState {
                frequency_hz: FIRST_HZ,
                ptt: rig.transmitting,
                connected: true,
                ..Default::default()
            })
        })
    }
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let rig = lock(&self.0);
        let state = RigState {
            ptt: rig.transmitting,
            ..Default::default()
        };
        let result = if rig.link {
            Ok(state)
        } else {
            Err(RigError::NotConnected)
        };
        Box::pin(std::future::ready(result))
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            match command {
                RigCommand::SetPtt(on) => {
                    let mut rig = lock(&self.0);
                    if !rig.link && !rig.sends_offline {
                        rig.log.push((Instant::now(), "refused"));
                        return Err(RigError::NotConnected);
                    }
                    rig.transmitting = *on;
                    let entry = if *on { "ON" } else { "OFF" };
                    rig.log.push((Instant::now(), entry));
                }
                _ => self.step("command", Stuck::Command).await,
            }
            Ok(())
        })
    }
}

async fn actor_station(sends_offline: bool) -> (CatRuntime, RigId, Arc<Mutex<ActorRig>>) {
    let rig = Arc::new(Mutex::new(ActorRig {
        log: Vec::new(),
        stuck: Stuck::Nothing,
        link: false,
        sends_offline,
        transmitting: false,
        entered: Arc::default(),
    }));
    let rig_id = RigId::new("rig-a").unwrap();
    let (service, mut handle) = RigService::spawn(
        rig_id.clone(),
        Box::new(ActorBackend(Arc::clone(&rig))),
        Duration::from_millis(200),
    );
    handle.attach_join_handle(tokio::spawn(service.run()));
    while handle.snapshot().lifecycle != RigServiceState::Ready {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let mut hub = RigHub::new();
    hub.register_rig(rig_id.clone(), handle).unwrap();
    hub.set_active_rx_target(RigTarget::rig_only(rig_id.clone()))
        .unwrap();
    let runtime = CatRuntime::with_hub(hub);
    runtime
        .request_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
        .await
        .expect("TX on the fake radio");
    (runtime, rig_id, rig)
}

/// Zatrzymuje atrapę w `stuck` i czeka, aż program tam wejdzie.
async fn get_stuck(rig: &Arc<Mutex<ActorRig>>, stuck: Stuck) {
    let entered = {
        let mut rig = lock(rig);
        rig.stuck = stuck;
        Arc::clone(&rig.entered)
    };
    timeout(Duration::from_secs(60), entered.notified())
        .await
        .expect("the program reached the stuck step");
}

fn first_after(rig: &Arc<Mutex<ActorRig>>, from: Instant, entry: &str) -> Option<Duration> {
    let rig = lock(rig);
    let (at, _) = rig.log.iter().find(|(at, e)| *at >= from && *e == entry)?;
    Some(*at - from)
}

fn lifecycle(runtime: &CatRuntime, rig: &RigId) -> RigServiceState {
    runtime.snapshot().rigs[rig].lifecycle
}

#[tokio::test(start_paused = true)]
async fn v160_ptt_off_interrupts_a_poll_and_the_link_stays_ready() {
    let (runtime, rig_id, rig) = actor_station(false).await;
    get_stuck(&rig, Stuck::Poll).await;
    let asked = Instant::now();
    let release = runtime.release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500));
    lock(&rig).stuck = Stuck::Nothing;
    release.await.expect("confirmed RX");
    let delay = first_after(&rig, asked, "OFF").expect("OFF");
    assert!(delay < Duration::from_millis(5), "{delay:?}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(lifecycle(&runtime, &rig_id), RigServiceState::Ready);
    assert_eq!(first_after(&rig, asked, "connect"), None, "reconnected");
    assert!(
        first_after(&rig, asked, "poll").is_some(),
        "polling stopped"
    );
}

#[tokio::test(start_paused = true)]
async fn v160_ptt_off_interrupts_waiting_for_another_command() {
    let (runtime, rig_id, rig) = actor_station(false).await;
    lock(&rig).stuck = Stuck::Command;
    runtime.set_frequency(SECOND_HZ);
    get_stuck(&rig, Stuck::Command).await;
    let asked = Instant::now();
    runtime
        .release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
        .await
        .expect("confirmed RX");
    let delay = first_after(&rig, asked, "OFF").expect("OFF");
    assert!(delay < Duration::from_millis(5), "{delay:?}");
    assert_eq!(lifecycle(&runtime, &rig_id), RigServiceState::Ready);
}

/// Sterownik, który umie wysłać OFF bez sesji, robi to od razu, a łączenie zaczyna się od nowa.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_interrupts_reconnecting() {
    let (runtime, rig_id, rig) = actor_station(true).await;
    lock(&rig).link = false;
    get_stuck(&rig, Stuck::Connect).await;
    let asked = Instant::now();
    let release = runtime.release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let delay = first_after(&rig, asked, "OFF").expect("OFF");
    assert!(delay < Duration::from_millis(5), "{delay:?}");
    lock(&rig).stuck = Stuck::Nothing;
    let _ = release.await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(lifecycle(&runtime, &rig_id), RigServiceState::Ready);
}

/// Bez łącza OFF nie ma jak wyjść: stan jest nieznany, a OFF wychodzi zaraz po połączeniu,
/// przed pierwszym odczytem. Odczekiwanie zostaje skrócone.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_without_a_link_goes_out_right_after_reconnecting() {
    let (runtime, rig_id, rig) = actor_station(false).await;
    lock(&rig).link = false;
    get_stuck(&rig, Stuck::Connect).await;
    let asked = Instant::now();
    let release = runtime.release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500));
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(first_after(&rig, asked, "refused").is_some());
    assert!(release.await.is_err(), "OFF did not reach the radio");
    let state = runtime.hub().lock().await.tx_arbiter().state().clone();
    assert!(matches!(state, TxArbiterState::Unknown { .. }), "{state:?}");
    assert!(lock(&rig).transmitting);

    let restored = Instant::now();
    lock(&rig).stuck = Stuck::Nothing;
    tokio::time::sleep(Duration::from_secs(60)).await;
    let off = first_after(&rig, restored, "OFF").expect("owed OFF");
    let poll = first_after(&rig, restored, "poll").expect("poll");
    let log: Vec<_> = lock(&rig).log.iter().map(|(_, e)| *e).collect();
    let last_connect = log.iter().rposition(|e| *e == "connect").unwrap();
    assert_eq!(log[last_connect + 1], "OFF", "{log:?}");
    assert!(off <= poll, "{log:?}");
    assert_eq!(log.iter().filter(|e| **e == "OFF").count(), 1, "{log:?}");
    assert!(!lock(&rig).transmitting);
}

/// Łączenie przerwane limitem usługi zwalnia port na czas przerwy przed następną próbą.
#[tokio::test(start_paused = true)]
async fn v160_timed_out_connect_frees_the_port_before_the_next_attempt() {
    let (runtime, _rig_id, rig) = actor_station(true).await;
    lock(&rig).link = false;
    get_stuck(&rig, Stuck::Connect).await;
    let asked = Instant::now();
    tokio::time::sleep(Duration::from_secs(60)).await;
    let freed = first_after(&rig, asked + Duration::from_millis(1), "disconnect")
        .expect("the port is released");
    let again =
        first_after(&rig, asked + Duration::from_millis(1), "connect").expect("next attempt");
    assert!(
        again - freed > Duration::from_millis(50),
        "held during the pause: {freed:?} {again:?}"
    );
    drop(runtime);
}

/// Odczekiwanie przed następną próbą nie opóźnia OFF.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_during_backoff_shortens_the_wait() {
    let (runtime, rig_id, rig) = actor_station(false).await;
    lock(&rig).link = false;
    while lifecycle(&runtime, &rig_id) != RigServiceState::Degraded {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let asked = Instant::now();
    let _ = runtime
        .release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
        .await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let delay = first_after(&rig, asked, "OFF").expect("OFF after a quick reconnect");
    assert!(delay < Duration::from_millis(5), "{delay:?}");
    assert!(!lock(&rig).transmitting);
}

// ---------------------------------------------------------------------------------------------
// Nieudane i przerwane łączenie (`F-LOW-07`)
// ---------------------------------------------------------------------------------------------

/// W którym miejscu i jak psuje się łączenie.
#[derive(Debug, Clone, Copy)]
enum Fault {
    /// Nikt nie słucha na porcie.
    Refused,
    /// Radio przyjmuje połączenie, ale nie kończy powitania.
    NoGreeting,
    /// Radio zrywa łącze zamiast odpowiedzieć na pytanie numer `n`.
    Cut(usize),
    /// Radio milczy od pytania numer `n`, a program porzuca próbę.
    Abandoned(usize),
}

impl Fault {
    fn break_radio(self, sim: &SharedSim) {
        let mut radio = lock(sim);
        match self {
            Self::Refused => {}
            Self::NoGreeting => radio.greets = false,
            Self::Cut(step) => radio.cut = Some(step),
            Self::Abandoned(step) => radio.hold = Some(step),
        }
    }
}

/// Próba łączenia z popsutym radiem. `false`: łączenie skończyło się, zanim doszło do usterki.
async fn connect_fails(backend: &mut dyn RigBackend, sim: &SharedSim, fault: Fault) -> bool {
    // Pytania bez odpowiedzi mają własne limity, więc całe łączenie może trwać sekundy.
    let limit = match fault {
        Fault::NoGreeting => Duration::from_millis(150),
        _ => Duration::from_secs(10),
    };
    let radio_is_silent = async {
        while lock(sim).held.is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let result = tokio::select! {
        result = timeout(limit, backend.connect()) => result.ok(),
        () = radio_is_silent => None,
    };
    let happened = {
        let radio = lock(sim);
        radio.closed || radio.held.is_some()
    };
    if matches!(fault, Fault::Cut(_) | Fault::Abandoned(_)) && !happened {
        assert!(matches!(result, Some(Ok(()))), "{fault:?}: {result:?}");
        return false;
    }
    if matches!(result, Some(Ok(()))) {
        // Brak odpowiedzi na pytanie, bez którego sesja może działać.
        backend.disconnect().await;
    }
    true
}

/// Naprawione radio jest przestrojone: tylko prawdziwa rozmowa pokaże nową częstotliwość.
async fn next_connect_talks(backend: &mut dyn RigBackend, sim: &SharedSim, context: &str) {
    backend
        .connect()
        .await
        .unwrap_or_else(|error| panic!("{context}: {error}"));
    let state = backend.poll().await.expect("poll");
    assert_eq!(state.frequency_hz, SECOND_HZ, "{context}");
    assert!(state.connected, "{context}");
    assert!(lock(sim).unknown.is_empty(), "{context}");
}

fn repair(sim: &SharedSim) {
    let mut radio = lock(sim);
    (radio.cut, radio.hold, radio.closed) = (None, None, false);
    radio.greets = true;
    radio.hz = SECOND_HZ;
}

/// Usterki kolejnych pytań; tabela kończy się na pierwszym pytaniu, którego łączenie nie zadaje.
const STEPS: [fn(usize) -> Fault; 2] = [Fault::Cut, Fault::Abandoned];

async fn serial_connect_table<B: RigBackend>(
    proto: Proto,
    questions: usize,
    new: fn(Line) -> B,
    replace: fn(&mut B, Line),
) {
    for fault in STEPS {
        let mut step = 0;
        loop {
            let sim = sim(proto);
            let context = format!("{proto:?} {:?}", fault(step));
            fault(step).break_radio(&sim);
            let first = line(&sim, usize::MAX);
            let port = Arc::downgrade(&first._port);
            let mut backend = new(first);
            if !connect_fails(&mut backend, &sim, fault(step)).await {
                break;
            }
            if matches!(fault(step), Fault::Cut(_)) {
                assert_eq!(
                    port.strong_count(),
                    0,
                    "{context}: the port is still in use"
                );
            }
            repair(&sim);
            replace(&mut backend, line(&sim, usize::MAX));
            next_connect_talks(&mut backend, &sim, &context).await;
            assert_eq!(port.strong_count(), 0, "{context}: the old port leaked");
            step += 1;
        }
        assert_eq!(
            step, questions,
            "{proto:?}: questions asked while connecting"
        );
    }
}

/// Po błędzie na dowolnym kroku następne `connect()` naprawdę rozmawia z radiem, a stary port
/// jest wolny.
#[tokio::test(start_paused = true)]
async fn v160_failed_connect_table_for_serial_protocols() {
    // `FA;`, `AI2;` i `AI;`: bez echa program sprawdza, czy radio włączyło powiadomienia.
    serial_connect_table(Proto::Kenwood, 3, kenwood, KenwoodBackend::replace_stream).await;
    serial_connect_table(Proto::Yaesu, 1, yaesu, YaesuBackend::replace_stream).await;
    serial_connect_table(
        Proto::Elecraft,
        5,
        elecraft,
        ElecraftBackend::replace_stream,
    )
    .await;
    // CI-V nie zadaje pytań przy łączeniu: pierwsza rozmowa to odczyt.
    serial_connect_table(Proto::Icom, 0, icom, IcomCiVBackend::replace_stream).await;
}

#[tokio::test]
async fn v160_failed_connect_table_for_network_protocols() {
    for proto in NETWORK {
        let mut faults = vec![Fault::Refused];
        if matches!(proto, Proto::Tci | Proto::Flex) {
            faults.push(Fault::NoGreeting);
        }
        for step in 0..12 {
            faults.extend(STEPS.map(|fault| fault(step)));
        }
        let mut failures = 0;
        for fault in faults {
            let sim = sim(proto);
            fault.break_radio(&sim);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = network_client(proto, address.port());
            if matches!(fault, Fault::Refused) {
                drop(listener);
                assert!(backend.connect().await.is_err(), "{proto:?}: refused");
                serve(TcpListener::bind(address).await.unwrap(), &sim);
            } else {
                serve(listener, &sim);
                if !connect_fails(backend.as_mut(), &sim, fault).await {
                    continue;
                }
            }
            failures += 1;
            repair(&sim);
            next_connect_talks(backend.as_mut(), &sim, &format!("{proto:?} {fault:?}")).await;
        }
        // Hamlib i TCI nie zadają pytań przy łączeniu, FLRig zadaje jedno.
        let expected = match proto {
            Proto::Hamlib => 1,
            Proto::Tci => 2,
            Proto::Flrig => 3,
            _ => 6,
        };
        assert!(failures >= expected, "{proto:?}: only {failures} faults");
    }
}

// ---------------------------------------------------------------------------------------------
// Diagnostyka CAT: ramki ON i OFF każdego protokołu (`V150-L4`)
// ---------------------------------------------------------------------------------------------

/// Ramki PTT z bufora diagnostyki jako tekst porównywany z drutem.
fn logged(registry: &FrameLogRegistry, direction: FrameDirection) -> Vec<String> {
    registry
        .snapshot()
        .rigs
        .iter()
        .flat_map(|rig| &rig.entries)
        .filter(|entry| entry.direction == direction)
        .map(|entry| entry.text.replace("\\n", "\n").replace("\\r", "\r"))
        .collect()
}

/// Ile razy ramka PTT stoi w buforze. FLRig zapisuje całe żądanie XML, Icom bajty ze spacjami.
fn logged_ptt(proto: Proto, sent: &[String], on: bool) -> usize {
    sent.iter()
        .filter(|text| {
            let frame = match proto {
                Proto::Icom => text.replace(' ', ""),
                Proto::Flrig => {
                    let value = format!("<i4>{}</i4>", u8::from(on));
                    let int = format!("<int>{}</int>", u8::from(on));
                    return text.contains("rig.set_ptt")
                        && (text.contains(&value) || text.contains(&int));
                }
                _ => text.trim().to_string(),
            };
            let radio = sim(proto);
            let radio = lock(&radio);
            if on {
                radio.is_on(&frame)
            } else {
                radio.is_off(&frame)
            }
        })
        .count()
}

/// Ile ramek ON i OFF radio dostało na drucie.
fn wired_ptt(sim: &SharedSim, on: bool) -> usize {
    let radio = lock(sim);
    let is = |frame: &&String| {
        if on {
            radio.is_on(frame)
        } else {
            radio.is_off(frame)
        }
    };
    radio.frames.iter().filter(is).count()
}

/// Osiem backendów: każda ramka ON i OFF z drutu jest w buforze dokładnie raz, odebrane
/// odpowiedzi też, także dla OFF przy rozłączeniu i z watchdoga.
async fn ptt_frames_are_logged_once(proto: Proto) {
    // Watchdog, rozłączenie i zwykłe OFF idą tą samą drogą sesji do sterownika.
    for (name, by_watchdog, by_shutdown) in [
        ("release", false, false),
        ("watchdog", true, false),
        ("shutdown", false, true),
    ] {
        let context = format!("{proto:?}, {name}");
        let registry = FrameLogRegistry::default();
        registry.set_enabled(true);
        let sim = sim(proto);
        let backend = if SERIAL.contains(&proto) {
            serial_backend(&sim, usize::MAX).0
        } else {
            network_backend(&sim).await
        };
        let rig = RigId::new("rig-1").unwrap();
        let (service, mut handle) = RigService::spawn_with_frame_log(
            rig.clone(),
            backend,
            Duration::from_millis(100),
            registry.log_for(&rig),
        );
        let service = if by_watchdog {
            service.with_tx_watchdog(Duration::from_millis(400))
        } else {
            service
        };
        handle.attach_join_handle(tokio::spawn(service.run()));
        let mut hub = RigHub::new();
        hub.register_rig(rig.clone(), handle).unwrap();
        let mut runtime = CatRuntime::with_hub(hub);
        tokio::time::sleep(Duration::from_millis(300)).await;
        runtime
            .request_tx_confirmed(rig.clone(), Duration::from_secs(3))
            .await
            .unwrap_or_else(|e| panic!("{context}: {e}"));
        if by_watchdog {
            tokio::time::sleep(Duration::from_millis(900)).await;
        } else if by_shutdown {
            runtime.shutdown(Duration::from_secs(3)).await.unwrap();
        } else {
            runtime
                .release_tx_confirmed(rig.clone(), Duration::from_secs(3))
                .await
                .unwrap_or_else(|e| panic!("{context}: {e}"));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let sent = logged(&registry, FrameDirection::Tx);
        for on in [true, false] {
            let wired = wired_ptt(&sim, on);
            assert!(wired > 0, "{context}, ON {on}: nothing on the wire");
            assert_eq!(
                logged_ptt(proto, &sent, on),
                wired,
                "{context}, ON {on}: {sent:#?}"
            );
        }
        // Odpowiedzi na ON i OFF.
        let received = logged(&registry, FrameDirection::Rx);
        if proto == Proto::Tci {
            for answer in ["trx:0,true;", "trx:0,false;"] {
                let count = received.iter().filter(|text| *text == answer).count();
                let wired = wired_ptt(&sim, answer.contains("true"));
                assert_eq!(count, wired, "{context}: {answer} {received:#?}");
            }
        }
        assert!(!received.is_empty(), "{context}");
    }
}

#[tokio::test(start_paused = true)]
async fn v160_ptt_frames_are_logged_once_for_serial_protocols() {
    for proto in SERIAL {
        ptt_frames_are_logged_once(proto).await;
    }
}

#[tokio::test]
async fn v160_ptt_frames_are_logged_once_for_network_protocols() {
    for proto in NETWORK {
        ptt_frames_are_logged_once(proto).await;
    }
}

// ---------------------------------------------------------------------------------------------
// FlexRadio: stan sprzed `xmit 1` nie potwierdza odbioru (`5A.1`)
// ---------------------------------------------------------------------------------------------

const FLEX_READY: &str = "S0123ABCD|interlock state=READY\n";
const FLEX_TX: &str = "S0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n";

/// Odpowiedzi atrapy na `xmit`: numer ostatniego `xmit 1`, numer i treść polecenia → linie
/// wysyłane po podanej liczbie milisekund od poprzedniej.
type FlexScript = fn(&str, &str, &str) -> Vec<(u64, String)>;

/// Radio zgłasza nadawanie dopiero po odpowiedzi na `xmit 0`.
fn flex_transmits_after_the_answer(on: &str, seq: &str, command: &str) -> Vec<(u64, String)> {
    match command {
        "xmit 0" if !on.is_empty() => vec![
            (0, format!("R{on}|0|\nR{seq}|0|\n")),
            (80, FLEX_TX.into()),
            (150, FLEX_READY.into()),
        ],
        "xmit 0" => vec![(0, format!("R{seq}|0|\n"))],
        _ => Vec::new(),
    }
}

/// Jak wyżej, a stan `READY` wysłany przed wykonaniem `xmit 1` dociera dopiero po nim.
fn flex_ready_still_on_the_way(on: &str, seq: &str, command: &str) -> Vec<(u64, String)> {
    match command {
        "xmit 1" => vec![(0, FLEX_READY.into())],
        _ => flex_transmits_after_the_answer(on, seq, command),
    }
}

/// Radio przyjmuje polecenia i nie zgłasza żadnej zmiany stanu.
fn flex_reports_nothing(_: &str, seq: &str, _: &str) -> Vec<(u64, String)> {
    vec![(0, format!("R{seq}|0|\n"))]
}

/// Odpowiedź na `xmit 1` przychodzi po rezygnacji programu z czekania na `xmit 0`.
fn flex_answers_too_late(on: &str, _: &str, command: &str) -> Vec<(u64, String)> {
    match command {
        "xmit 0" => vec![(FLEX_CONFIRM.as_millis() as u64 + 50, format!("R{on}|0|\n"))],
        _ => Vec::new(),
    }
}

/// Blokada nadawania: odmowa i powrót do `READY` przychodzą razem.
fn flex_refuses_and_returns(_: &str, seq: &str, command: &str) -> Vec<(u64, String)> {
    let states = match command {
        "xmit 1" => {
            "S0123ABCD|interlock state=PTT_REQUESTED reason=AMP:TG\nS0123ABCD|interlock state=READY\n"
        }
        _ => "",
    };
    vec![(0, format!("R{seq}|0|\n{states}"))]
}

/// Limit czekania sterownika na potwierdzenie w tych testach.
const FLEX_CONFIRM: Duration = Duration::from_millis(400);

/// Linie na łączu w kolejności: polecenia programu i wysłane stany radia.
type FlexWire = Arc<Mutex<Vec<String>>>;

async fn flex_radio(script: FlexScript) -> (FlexRadioBackend, FlexWire) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let wire = FlexWire::default();
    let log = Arc::clone(&wire);
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let (socket, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = socket.into_split();
        writer.write_all(b"V3.7.4\nH0123ABCD\n").await.unwrap();
        let mut lines = BufReader::new(reader).lines();
        let mut on = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let Some((seq, command)) = line.strip_prefix('C').and_then(|l| l.split_once('|'))
            else {
                continue;
            };
            lock(&log).push(command.to_string());
            if command == "xmit 1" {
                on = seq.to_string();
            }
            let answers = match command {
                "info" => vec![(0, format!("R{seq}|0|model=FLEX-6600\n"))],
                "sub tx all" => vec![(0, format!("R{seq}|0|\n{FLEX_READY}"))],
                "xmit 0" | "xmit 1" => script(&on, seq, command),
                _ => vec![(0, format!("R{seq}|0|\n"))],
            };
            for (wait, text) in answers {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                for state in ["READY", "TRANSMITTING"] {
                    if text.contains(state) {
                        lock(&log).push(state.to_string());
                    }
                }
                if writer.write_all(text.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    });
    let config = FlexRadioConfig {
        host: "127.0.0.1".into(),
        port,
        write_timeout: FLEX_CONFIRM,
        read_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    (FlexRadioBackend::new(config, Some("FLEX-6600")), wire)
}

/// Połączone radio, które zgłosiło `READY`.
async fn flex_receiving(script: FlexScript) -> (FlexRadioBackend, FlexWire) {
    let (mut flex, wire) = flex_radio(script).await;
    flex.connect().await.unwrap();
    timeout(Duration::from_secs(10), async {
        while !flex.ptt_reading_fresh() {
            flex.poll().await.unwrap();
        }
    })
    .await
    .expect("READY from the radio");
    assert!(flex.is_rx_confirmed());
    (flex, wire)
}

async fn flex_interrupted_on(flex: &mut FlexRadioBackend) {
    let on = timeout(
        Duration::from_millis(20),
        flex.execute(&RigCommand::SetPtt(true)),
    );
    assert!(on.await.is_err(), "ON was still waiting");
}

fn wire_count(wire: &FlexWire, entry: &str) -> usize {
    lock(wire).iter().filter(|line| *line == entry).count()
}

/// „ON, zaraz OFF”: `READY` sprzed `xmit 1` nie jest potwierdzeniem odbioru.
#[tokio::test]
async fn v160_flex_state_from_before_on_does_not_confirm_receive() {
    for script in [
        flex_transmits_after_the_answer as FlexScript,
        flex_ready_still_on_the_way,
    ] {
        let (mut flex, wire) = flex_receiving(script).await;
        flex_interrupted_on(&mut flex).await;
        assert!(!flex.ptt_reading_fresh());
        flex.execute(&RigCommand::SetPtt(false)).await.unwrap();
        // Potwierdzenie przyszło po nadawaniu, a nie przed nim.
        let log = lock(&wire).clone();
        assert_eq!(log[log.len() - 2..], ["TRANSMITTING", "READY"], "{log:?}");
        assert!(flex.is_rx_confirmed() && flex.ptt_reading_fresh());
        assert_eq!(wire_count(&wire, "xmit 1"), 1);
        assert_eq!(wire_count(&wire, "xmit 0"), 1);
    }
}

/// Ten sam przebieg przez usługę i hub: arbiter czeka na koniec nadawania.
#[tokio::test]
async fn v160_flex_arbiter_is_not_released_before_the_transmission_ends() {
    let (runtime, rig, wire) = flex_station(flex_transmits_after_the_answer).await;
    let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), FLEX_LIMIT));
    wait_for_wire(&wire, "xmit 1").await;
    runtime
        .release_tx_confirmed(rig, FLEX_LIMIT)
        .await
        .expect("confirmed RX");
    let log = lock(&wire).clone();
    assert_eq!(log[log.len() - 2..], ["TRANSMITTING", "READY"], "{log:?}");
    assert!(on.await.unwrap().is_err());
    let state = runtime.hub().lock().await.tx_arbiter().state().clone();
    assert_eq!(state, TxArbiterState::Idle);
    assert_eq!(wire_count(&wire, "xmit 1"), 1);
}

/// OFF bez wcześniejszego ON (np. „STOP nadawania” w czasie odbioru) kończy się od razu.
#[tokio::test]
async fn v160_flex_off_without_on_ends_at_once() {
    let (mut flex, wire) = flex_receiving(flex_transmits_after_the_answer).await;
    let asked = Instant::now();
    flex.execute(&RigCommand::SetPtt(false)).await.unwrap();
    assert!(asked.elapsed() < FLEX_CONFIRM / 2, "{:?}", asked.elapsed());
    assert!(flex.is_rx_confirmed() && flex.ptt_reading_fresh());
    assert_eq!(wire_count(&wire, "xmit 0"), 1);
}

/// Radio, które po ON nic nie zgłasza: OFF wychodzi, a stan zostaje nieznany.
#[tokio::test]
async fn v160_flex_silent_radio_stays_unknown_after_off() {
    let (mut flex, wire) = flex_receiving(flex_reports_nothing).await;
    flex_interrupted_on(&mut flex).await;
    for sent in 1..=2 {
        let off = flex.execute(&RigCommand::SetPtt(false)).await;
        assert!(matches!(off, Err(RigError::Timeout { .. })), "{off:?}");
        assert_eq!(wire_count(&wire, "xmit 0"), sent);
        flex.verify_ptt().await.unwrap();
        flex.poll().await.unwrap();
        assert!(!flex.is_rx_confirmed() && !flex.ptt_reading_fresh());
    }
    assert_eq!(wire_count(&wire, "xmit 1"), 1);
}

#[tokio::test]
async fn v160_flex_silent_radio_leaves_the_arbiter_unknown() {
    let (runtime, rig, wire) = flex_station(flex_reports_nothing).await;
    let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), FLEX_LIMIT));
    wait_for_wire(&wire, "xmit 1").await;
    let off = runtime.release_tx_confirmed(rig, FLEX_LIMIT).await;
    assert!(off.is_err(), "{off:?}");
    assert!(on.await.unwrap().is_err());
    let state = runtime.hub().lock().await.tx_arbiter().state().clone();
    assert!(matches!(state, TxArbiterState::Unknown { .. }), "{state:?}");
    assert!(wire_count(&wire, "xmit 0") >= 1);
    assert_eq!(wire_count(&wire, "xmit 1"), 1);
}

/// Spóźniona odpowiedź na `xmit 1` nie zamienia starego stanu w świeży odczyt.
#[tokio::test]
async fn v160_flex_late_answer_does_not_refresh_an_old_state() {
    let (mut flex, _wire) = flex_receiving(flex_answers_too_late).await;
    flex_interrupted_on(&mut flex).await;
    assert!(flex.execute(&RigCommand::SetPtt(false)).await.is_err());
    tokio::time::sleep(Duration::from_millis(150)).await;
    flex.verify_ptt().await.unwrap();
    assert!(!flex.is_rx_confirmed() && !flex.ptt_reading_fresh());
    flex.poll().await.unwrap();
    assert!(!flex.is_rx_confirmed() && !flex.ptt_reading_fresh());
}

/// `READY` odebrane razem z odmową ON jest świeże i nie ginie: OFF kończy się od razu.
#[tokio::test]
async fn v160_flex_ready_received_with_a_refusal_confirms_receive() {
    let (mut flex, wire) = flex_receiving(flex_refuses_and_returns).await;
    let on = flex.execute(&RigCommand::SetPtt(true)).await;
    assert!(matches!(on, Err(RigError::Protocol { .. })), "{on:?}");
    flex.execute(&RigCommand::SetPtt(false)).await.unwrap();
    assert!(flex.is_rx_confirmed() && flex.ptt_reading_fresh());
    assert_eq!(wire_count(&wire, "xmit 1"), 1);
}

const FLEX_LIMIT: Duration = Duration::from_millis(1500);

async fn flex_station(script: FlexScript) -> (CatRuntime, RigId, FlexWire) {
    let (flex, wire) = flex_radio(script).await;
    let rig_id = RigId::new("flex").unwrap();
    let (service, mut handle) =
        RigService::spawn(rig_id.clone(), Box::new(flex), Duration::from_millis(50));
    handle.attach_join_handle(tokio::spawn(service.run()));
    timeout(Duration::from_secs(10), async {
        while handle.snapshot().last_ptt_observation.is_none() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("READY from the radio");
    let mut hub = RigHub::new();
    hub.register_rig(rig_id.clone(), handle).unwrap();
    hub.set_active_rx_target(RigTarget::rig_only(rig_id.clone()))
        .unwrap();
    (CatRuntime::with_hub(hub), rig_id, wire)
}

async fn wait_for_wire(wire: &FlexWire, entry: &str) {
    timeout(Duration::from_secs(10), async {
        while wire_count(wire, entry) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {entry}: {:?}", lock(wire)));
}

// ---------------------------------------------------------------------------------------------
// `v1.6.0` 7A: co jest potwierdzeniem radia
// ---------------------------------------------------------------------------------------------

/// ON i OFF na radiu, które nie słucha (`obeys == false`) albo słucha. Przed prawdziwą
/// odpowiedzią przychodzi `lie`, a łącze z echem oddaje też wszystko, co wysłał program.
async fn ptt_confirmation(proto: Proto, echo: bool, obeys: bool, on: bool, lie: Option<&[u8]>) {
    let shown = lie.map(String::from_utf8_lossy);
    let context = format!("{proto:?}, echo {echo}, obeys {obeys}, ON {on}, lie {shown:?}");
    let sim = sim(proto);
    lock(&sim).echo = echo;
    let mut backend = if SERIAL.contains(&proto) {
        serial_backend(&sim, usize::MAX).0
    } else {
        network_backend(&sim).await
    };
    backend.connect().await.expect(&context);
    let state = backend.poll().await.expect(&context);
    assert_eq!(state.frequency_hz, FIRST_HZ, "{context}");
    if !on {
        set_ptt(&mut backend, true).await.expect(&context);
    }
    {
        let mut radio = lock(&sim);
        radio.obeys_on = obeys;
        radio.obeys_off = obeys;
        radio.lie = lie.map(|bytes| (on, bytes.to_vec()));
    }
    let sent = set_ptt(&mut backend, on).await;
    if on {
        assert_eq!(sent.is_ok(), obeys, "{context}: {sent:?}");
        if obeys {
            assert!(backend.poll().await.expect(&context).ptt, "{context}");
        }
        return;
    }
    let proven = sent.is_ok() && receive_is_proven(&mut backend).await;
    assert_eq!(proven, obeys, "{context}: {sent:?}");
    // Dopóki odbiór nie jest potwierdzony, rozłączenie jest winne radiu jeszcze jedno OFF.
    let mark = lock(&sim).frames.len();
    backend.disconnect().await;
    let owed = || {
        let radio = lock(&sim);
        radio.frames[mark..].iter().any(|f| radio.is_off(f))
    };
    // Atrapa sieciowa czyta gniazdo we własnym zadaniu, więc ramka może dojść chwilę później.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !obeys && !owed() {
        let sent = lock(&sim).frames[mark..].to_vec();
        assert!(Instant::now() < deadline, "{context}: {sent:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Własne polecenie odbite przez łącze (konwerter, izolator, serwer portu) nie jest odpowiedzią.
#[tokio::test(start_paused = true)]
async fn v160_7a_an_echo_of_the_own_command_confirms_nothing() {
    for proto in SERIAL {
        for echo in [false, true] {
            for obeys in [true, false] {
                ptt_confirmation(proto, echo, obeys, false, None).await;
                // Icom potwierdza ON ramką `FB`, a nie odczytem.
                if obeys || proto != Proto::Icom {
                    ptt_confirmation(proto, echo, obeys, true, None).await;
                }
            }
        }
    }
}

/// Ramka bez udokumentowanej wartości ani odpowiedź na coś innego nie potwierdza PTT.
#[tokio::test(start_paused = true)]
async fn v160_7a_only_a_documented_value_confirms_ptt() {
    let table: [(Proto, bool, &[&str]); 6] = [
        (Proto::Kenwood, true, &["TX;", "TX3;", "RX;", "RX1;"]),
        (Proto::Kenwood, false, &["TX;", "TX0;", "RX1;", "RX?;"]),
        (Proto::Yaesu, true, &["TX;", "TX3;", "TX9;"]),
        (Proto::Yaesu, false, &["TX;", "TX3;", "TX00;"]),
        (Proto::Elecraft, true, &["TX;", "TX1;", "RX;"]),
        (Proto::Elecraft, false, &["RX;", "TX0;", "TX;"]),
    ];
    for (proto, on, lies) in table {
        for lie in lies {
            ptt_confirmation(proto, false, false, on, Some(lie.as_bytes())).await;
        }
    }
    // Icom: `FB` na OFF znaczy tylko „przyjęte”, a zgłoszenie bez wartości nic nie znaczy.
    for lie in [civ(&[0xFB]), civ(&[0x1C, 0x00])] {
        ptt_confirmation(Proto::Icom, false, false, false, Some(&lie)).await;
    }
}

#[tokio::test]
async fn v160_7a_only_a_documented_value_confirms_ptt_over_the_network() {
    ptt_confirmation(Proto::Hamlib, false, false, false, None).await;
    ptt_confirmation(Proto::Flrig, false, false, false, None).await;
    for lie in ["trx:1,false;", "trx:0,true;"] {
        ptt_confirmation(Proto::Tci, false, false, false, Some(lie.as_bytes())).await;
    }
    ptt_confirmation(Proto::Tci, false, false, true, Some(b"trx:1,true;")).await;
    // Spóźnione „odbiera” sprzed polecenia nie kończy wymiany, gdy radio przechodzi na nadawanie.
    ptt_confirmation(Proto::Tci, false, true, true, Some(b"trx:0,false;")).await;
    let ready = b"S0123ABCD|interlock state=READY\n";
    ptt_confirmation(Proto::Flex, false, false, false, Some(ready)).await;
}

/// Modele bez `IF` potwierdzają odbiór samym `RX;`: decyduje opis modelu, a nie nazwa ramki.
#[tokio::test(start_paused = true)]
async fn v160_7a_a_bare_rx_confirms_receive_only_where_the_manual_says_so() {
    for (answer, confirmed) in [
        ("RX;", true),
        ("RX1;", false),
        ("TX;", false),
        ("TX0;", false),
    ] {
        let sim = sim(Proto::Kenwood);
        let mut backend =
            KenwoodBackend::with_stream(line(&sim, usize::MAX), KENWOOD_TS890S.clone());
        backend.connect().await.expect(answer);
        lock(&sim).lie = Some((true, b"TX0;".to_vec()));
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect(answer);
        assert!(backend.current_state().ptt, "{answer}");
        lock(&sim).lie = Some((false, answer.as_bytes().to_vec()));
        let _ = backend.execute(&RigCommand::SetPtt(false)).await;
        assert_eq!(!backend.current_state().ptt, confirmed, "{answer}");
        let mark = lock(&sim).frames.len();
        backend.disconnect().await;
        let owed = lock(&sim).frames[mark..].contains(&"RX;".to_string());
        assert_eq!(owed, !confirmed, "{answer}");
    }
}
