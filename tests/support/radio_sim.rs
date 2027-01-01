// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Atrapa radia szeregowego z dwoma VFO, splitem i pamięcią ustawień (`v1.6.0` 7A).
//!
//! **Zero sprzętu, zero portów, zero RF.** Odpowiada według dokumentacji poleceń danego modelu:
//! ustawienie zmienia stan, a pytanie zwraca stan, więc test widzi, co radio naprawdę zrobiło.
//! Polecenie, którego model nie zna, dostaje `?;` i trafia na listę `unknown`.

#![allow(dead_code)]

use splogbook::cat::backend::RigBackend;
use splogbook::cat::native::elecraft::{ELECRAFT_K3_PROFILE, ELECRAFT_K4_PROFILE, ElecraftBackend};
use splogbook::cat::native::kenwood::KenwoodBackend;
use splogbook::cat::native::registry::{
    KENWOOD_TS590S, KENWOOD_TS890S, KENWOOD_TS990S, YAESU_FT991A, YAESU_FTDX10, YAESU_FTDX101D,
    YAESU_FTDX3000,
};
use splogbook::cat::native::yaesu::YaesuBackend;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

pub const HZ_A: u64 = 7_074_000;
pub const HZ_B: u64 = 7_081_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Ts590,
    Ts890,
    Ts990,
    Ftdx101,
    Ftdx10,
    Ftdx3000,
    Ft991a,
    K3,
    K4,
    /// Icom z poleceniem `26` i bez niego.
    Ic7300,
    Ic706,
    Tci,
    Flrig,
    Hamlib,
}

pub const YAESU: [Model; 4] = [
    Model::Ftdx101,
    Model::Ftdx10,
    Model::Ftdx3000,
    Model::Ft991a,
];
pub const KENWOOD: [Model; 3] = [Model::Ts590, Model::Ts890, Model::Ts990];
pub const ELECRAFT: [Model; 2] = [Model::K3, Model::K4];

pub fn all_models() -> Vec<Model> {
    [&YAESU[..], &KENWOOD, &ELECRAFT].concat()
}

/// Split oraz częstotliwość i emisja odbioru i nadawania w jednej chwili.
pub type Moment = (bool, (u64, char), (u64, char));

#[derive(Debug, Clone)]
pub struct Radio {
    pub model: Model,
    /// Częstotliwość, kod emisji i podemisja danych VFO A i B.
    pub hz: [u64; 2],
    pub mode: [char; 2],
    pub data: [char; 2],
    /// Radio odbiera na VFO B.
    pub on_b: bool,
    /// Radio nadaje na drugim VFO.
    pub split: bool,
    pub tx: bool,
    pub rit: bool,
    pub xit: bool,
    pub offset: i32,
    pub watts: u16,
    pub notify: bool,
    /// Elecraft: włączenie powiadomień ma odpowiedź.
    pub ai_echo: bool,
    /// Nie odpowiada na nic.
    pub silent: bool,
    /// Początki poleceń, na które radio odpowiada `?;`.
    pub refuses: Vec<&'static str>,
    /// Początki ustawień, które radio przyjmuje, ale zostaje przy starej wartości.
    pub ignores: Vec<&'static str>,
    /// Zły bajt wysłany przed następną odpowiedzią.
    pub noise: Option<u8>,
    /// Elecraft: tyle odpowiedzi `IF;` podaje jeszcze stare RIT.
    pub late_offset: u8,
    pub frames: Vec<String>,
    pub unknown: Vec<String>,
    /// Stan po każdej ramce: czy split, odbiór i nadawanie.
    pub history: Vec<Moment>,
}

pub type SharedRadio = Arc<Mutex<Radio>>;

pub fn lock(radio: &SharedRadio) -> MutexGuard<'_, Radio> {
    radio.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Radio na `LSB` (kod 1 u wszystkich trzech producentów), VFO A, bez splitu.
pub fn radio(model: Model) -> SharedRadio {
    Arc::new(Mutex::new(Radio {
        model,
        hz: [HZ_A, HZ_B],
        mode: ['1', '1'],
        data: ['0', '0'],
        on_b: false,
        split: false,
        tx: false,
        rit: false,
        xit: false,
        offset: 0,
        watts: 50,
        notify: false,
        ai_echo: true,
        silent: false,
        refuses: Vec::new(),
        ignores: Vec::new(),
        noise: None,
        late_offset: 0,
        frames: Vec::new(),
        unknown: Vec::new(),
        history: Vec::new(),
    }))
}

pub fn backend(radio: &SharedRadio) -> Box<dyn RigBackend> {
    let (program, wire) = tokio::io::duplex(4096);
    tokio::spawn(serve(wire, Arc::clone(radio)));
    let model = lock(radio).model;
    match model {
        Model::Ts590 => Box::new(KenwoodBackend::with_stream(program, KENWOOD_TS590S.clone())),
        Model::Ts890 => Box::new(KenwoodBackend::with_stream(program, KENWOOD_TS890S.clone())),
        Model::Ts990 => Box::new(KenwoodBackend::with_stream(program, KENWOOD_TS990S.clone())),
        Model::Ftdx101 => Box::new(YaesuBackend::with_stream(program, YAESU_FTDX101D.clone())),
        Model::Ftdx10 => Box::new(YaesuBackend::with_stream(program, YAESU_FTDX10.clone())),
        Model::Ftdx3000 => Box::new(YaesuBackend::with_stream(program, YAESU_FTDX3000.clone())),
        Model::Ft991a => Box::new(YaesuBackend::with_stream(program, YAESU_FT991A.clone())),
        Model::K3 => Box::new(ElecraftBackend::with_stream(
            program,
            ELECRAFT_K3_PROFILE.clone(),
        )),
        Model::K4 => Box::new(ElecraftBackend::with_stream(
            program,
            ELECRAFT_K4_PROFILE.clone(),
        )),
        other => panic!("{other:?} is in net_sim"),
    }
}

async fn serve(mut wire: DuplexStream, radio: SharedRadio) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 512];
    while let Ok(size @ 1..) = wire.read(&mut chunk).await {
        buffer.extend_from_slice(&chunk[..size]);
        while let Some(end) = buffer.iter().position(|byte| *byte == b';') {
            let frame: Vec<u8> = buffer.drain(..=end).collect();
            let frame = String::from_utf8_lossy(&frame).into_owned();
            let reply = lock(&radio).receive(&frame);
            let noise = lock(&radio).noise.take();
            let reply = [noise.as_slice(), reply.as_bytes()].concat();
            if !reply.is_empty() && wire.write_all(&reply).await.is_err() {
                return;
            }
        }
    }
}

impl Radio {
    pub fn is_kenwood(&self) -> bool {
        KENWOOD.contains(&self.model)
    }

    pub fn is_yaesu(&self) -> bool {
        YAESU.contains(&self.model)
    }

    pub fn tx_on_b(&self) -> bool {
        self.on_b != self.split
    }

    /// Częstotliwość i kod emisji, z którymi radio by nadało.
    pub fn transmits_on(&self) -> (u64, char) {
        let vfo = usize::from(self.tx_on_b());
        (self.hz[vfo], self.mode[vfo])
    }

    pub fn receives_on(&self) -> (u64, char) {
        let vfo = usize::from(self.on_b);
        (self.hz[vfo], self.mode[vfo])
    }

    /// Ile razy radio dostało ramkę.
    pub fn count(&self, frame: &str) -> usize {
        self.frames.iter().filter(|sent| *sent == frame).count()
    }

    /// Zapamiętuje stan, w którym radio jest po poleceniu.
    pub fn remember(&mut self) {
        let now = (self.split, self.receives_on(), self.transmits_on());
        if self.history.last() != Some(&now) {
            self.history.push(now);
        }
    }

    pub fn swap_vfos(&mut self) {
        self.hz.swap(0, 1);
        self.mode.swap(0, 1);
        self.data.swap(0, 1);
    }

    fn receive(&mut self, frame: &str) -> String {
        let reply = self.reply_to(frame);
        self.remember();
        reply
    }

    fn reply_to(&mut self, frame: &str) -> String {
        self.frames.push(frame.to_string());
        if self.silent {
            return String::new();
        }
        if self.refuses.iter().any(|start| frame.starts_with(start)) {
            return "?;".to_string();
        }
        let before = self.clone();
        let Some(reply) = self.obey(frame) else {
            self.unknown.push(frame.to_string());
            return "?;".to_string();
        };
        if self.ignores.iter().any(|start| frame.starts_with(start)) {
            let frames = std::mem::take(&mut self.frames);
            *self = Self { frames, ..before };
            let Some(read) = self.read_of(frame) else {
                return String::new();
            };
            return if reply.is_empty() {
                reply
            } else {
                self.obey(&read).unwrap_or_default()
            };
        }
        reply
    }

    /// Pytanie o wartość, którą zmienia to ustawienie.
    fn read_of(&self, frame: &str) -> Option<String> {
        let keeps_digit = frame.starts_with("OM") || (self.is_yaesu() && frame.starts_with("MD"));
        let size = if keeps_digit { 3 } else { 2 };
        frame.get(..size).map(|name| format!("{name};"))
    }

    fn obey(&mut self, frame: &str) -> Option<String> {
        let name = frame.get(..2)?;
        let value = frame.get(2..frame.len() - 1)?;
        let (b_side, value) = match value.strip_prefix('$') {
            Some(rest) if ELECRAFT.contains(&self.model) => (true, rest),
            _ => (false, value),
        };
        if let Some(reply) = self.common(name, value) {
            return Some(reply);
        }
        if self.is_yaesu() {
            self.yaesu(name, value)
        } else if self.is_kenwood() {
            self.kenwood(name, value)
        } else {
            self.elecraft(name, value, b_side)
        }
    }

    /// Odpowiedź na ustawienie: Kenwood odsyła je przy włączonych powiadomieniach.
    fn done(&self, name: &str, value: &str) -> String {
        if self.is_kenwood() && self.notify {
            format!("{name}{value};")
        } else {
            String::new()
        }
    }

    fn common(&mut self, name: &str, value: &str) -> Option<String> {
        let digits = match self.model {
            Model::Ftdx3000 => 8,
            _ if self.is_yaesu() => 9,
            _ => 11,
        };
        match (name, value) {
            ("FA" | "FB", "") => {
                let hz = self.hz[usize::from(name == "FB")];
                Some(format!("{name}{hz:0digits$};"))
            }
            ("FA" | "FB", _) if value.len() == digits => {
                self.hz[usize::from(name == "FB")] = value.parse().ok()?;
                Some(self.done(name, value))
            }
            ("PC", "") => Some(format!("PC{:03};", self.watts)),
            ("PC", _) => {
                self.watts = value.parse().ok()?;
                Some(self.done(name, value))
            }
            ("RT", "0" | "1") => {
                self.rit = value == "1";
                Some(self.done(name, value))
            }
            ("XT", "0" | "1") => {
                self.xit = value == "1";
                Some(self.done(name, value))
            }
            ("RT", "") => Some(format!("RT{};", u8::from(self.rit))),
            ("XT", "") => Some(format!("XT{};", u8::from(self.xit))),
            ("RC", "") => {
                self.offset = 0;
                Some(String::new())
            }
            ("RU" | "RD", _) if !value.is_empty() => {
                let step: i32 = value.parse().ok()?;
                self.offset += if name == "RU" { step } else { -step };
                Some(String::new())
            }
            _ => None,
        }
    }

    fn yaesu(&mut self, name: &str, value: &str) -> Option<String> {
        let model = self.model;
        let has_st = matches!(model, Model::Ftdx101 | Model::Ftdx10);
        let two_modes = has_st;
        Some(match (name, value) {
            ("ID", "") => "ID0681;".to_string(),
            ("AI", "0" | "1") => {
                self.notify = value == "1";
                String::new()
            }
            ("MD", "0") => {
                let vfo = usize::from(!two_modes && self.on_b);
                format!("MD0{};", self.mode[vfo])
            }
            ("MD", "1") if two_modes => format!("MD1{};", self.mode[1]),
            ("MD", _) if value.len() == 2 => {
                let mut signs = value.chars();
                let vfo = match signs.next()? {
                    '0' => usize::from(!two_modes && self.on_b),
                    '1' if two_modes => 1,
                    _ => return None,
                };
                self.mode[vfo] = signs.next()?;
                String::new()
            }
            ("VS", "") if model != Model::Ft991a => format!("VS{};", u8::from(self.on_b)),
            ("VS", "0" | "1") if model != Model::Ft991a => {
                // Nadaje dalej to samo VFO co przed zmianą odbiorczego.
                let tx_b = self.tx_on_b() && self.split;
                self.on_b = value == "1";
                self.split = self.split && tx_b != self.on_b;
                String::new()
            }
            ("ST", "") if has_st => format!("ST{};", u8::from(self.split)),
            ("ST", "0" | "1") if has_st => {
                self.split = value == "1";
                String::new()
            }
            ("FT", "") => format!("FT{};", u8::from(self.tx_on_b())),
            // Przełącza VFO nadawcze, niezależnie od cyfry.
            ("FT", "0" | "1") => {
                self.split = !self.split;
                String::new()
            }
            ("FT", "2" | "3") => {
                self.split = (value == "3") != self.on_b;
                String::new()
            }
            ("SV", "") => {
                self.hz.swap(0, 1);
                self.mode.swap(0, 1);
                String::new()
            }
            ("TX", "") => format!("TX{};", u8::from(self.tx)),
            ("TX", "0" | "1") => {
                self.tx = value == "1";
                String::new()
            }
            ("SM", "0") => "SM0100;".to_string(),
            // Dane drugiego VFO w tym samym układzie co `IF`.
            ("OI", "") if !two_modes => {
                let digits = if model == Model::Ftdx3000 { 8 } else { 9 };
                format!("OI001{:0digits$}+000000{}00000;", self.hz[1], self.mode[1])
            }
            ("IF", "") => {
                let digits = if model == Model::Ftdx3000 { 8 } else { 9 };
                format!(
                    "IF001{:0digits$}{:+05}{}{}{}00000;",
                    self.hz[0],
                    self.offset,
                    u8::from(self.rit),
                    u8::from(self.xit),
                    self.mode[0]
                )
            }
            _ => return None,
        })
    }

    fn kenwood(&mut self, name: &str, value: &str) -> Option<String> {
        let model = self.model;
        let rx = usize::from(self.on_b);
        Some(match (name, value) {
            ("ID", "") => match model {
                Model::Ts590 => "ID021;",
                Model::Ts990 => "ID022;",
                _ => "ID024;",
            }
            .to_string(),
            ("AI", "") => format!("AI{};", if self.notify { 2 } else { 0 }),
            ("AI", "0" | "2") => {
                self.notify = value == "2";
                self.done(name, value)
            }
            ("MD", "") if model == Model::Ts590 => format!("MD{};", self.mode[rx]),
            ("MD", _) if model == Model::Ts590 => {
                self.mode[rx] = value.chars().next()?;
                self.done(name, value)
            }
            // TS-990S: `0` to pasmo MAIN, `1` to SUB. TS-890S: `0` to VFO w użyciu, `1` drugie.
            ("OM", "0" | "1") if model != Model::Ts590 => {
                let vfo = usize::from(value == "1");
                let vfo = if model == Model::Ts990 { vfo } else { vfo ^ rx };
                format!("OM{value}{};", self.mode[vfo])
            }
            ("OM", _) if model != Model::Ts590 && value.len() == 2 => {
                let vfo = usize::from(value.starts_with('1'));
                let vfo = if model == Model::Ts990 { vfo } else { vfo ^ rx };
                self.mode[vfo] = value.chars().nth(1)?;
                self.done(name, value)
            }
            ("FR", "") if model != Model::Ts990 => format!("FR{};", u8::from(self.on_b)),
            ("FR", "0" | "1") if model != Model::Ts990 => {
                self.on_b = value == "1";
                self.split = false;
                self.done(name, value)
            }
            ("CB", "") if model == Model::Ts990 => format!("CB{};", u8::from(self.on_b)),
            ("CB", "0" | "1") if model == Model::Ts990 => {
                self.on_b = value == "1";
                self.done(name, value)
            }
            ("FT", "") if model == Model::Ts590 => format!("FT{};", u8::from(self.tx_on_b())),
            ("FT", "0" | "1") if model == Model::Ts590 => {
                self.split = (value == "1") != self.on_b;
                self.done(name, value)
            }
            ("TB", "") if model != Model::Ts590 => format!("TB{};", u8::from(self.split)),
            ("TB", "0" | "1") if model != Model::Ts590 => {
                self.split = value == "1";
                self.done(name, value)
            }
            ("TX", _) => {
                self.tx = true;
                self.done("TX", "0")
            }
            ("RX", _) => {
                self.tx = false;
                self.done("RX", "")
            }
            ("SM", "0") if model != Model::Ts890 => "SM000015;".to_string(),
            ("SM", "") if model == Model::Ts890 => "SM0015;".to_string(),
            ("IF", "") if model == Model::Ts590 => format!(
                "IF{:011}     {:+05}{}{}000{}{}{}0{}0000;",
                self.hz[rx],
                self.offset,
                u8::from(self.rit),
                u8::from(self.xit),
                u8::from(self.tx),
                self.mode[rx],
                rx,
                u8::from(self.split)
            ),
            _ => return None,
        })
    }

    /// Elecraft odbiera zawsze na VFO A; `$` w poleceniu oznacza VFO B.
    fn elecraft(&mut self, name: &str, value: &str, b_side: bool) -> Option<String> {
        let vfo = usize::from(b_side);
        let mark = if b_side { "$" } else { "" };
        let k4 = self.model == Model::K4;
        Some(match (name, value) {
            ("ID", "") => "ID017;".to_string(),
            ("OM", "") => "OMAP----------;".to_string(),
            ("AI", "") => format!("AI{};", if self.notify { 2 } else { 0 }),
            ("AI", _) => {
                self.notify = value != "0";
                if self.ai_echo {
                    format!("AI{value};")
                } else {
                    String::new()
                }
            }
            ("MD", "") => format!("MD{mark}{};", self.mode[vfo]),
            ("MD", _) => {
                self.mode[vfo] = value.chars().next()?;
                String::new()
            }
            // K3 ma jedno `DT` dla obu VFO.
            ("DT", _) if b_side && !k4 => return None,
            ("DT", "") => format!("DT{mark}{};", self.data[vfo]),
            ("DT", _) => {
                let data = value.chars().next()?;
                self.data[vfo] = data;
                if !k4 {
                    self.data[1] = data;
                }
                String::new()
            }
            ("SW", "T11") if !k4 => {
                self.swap_vfos();
                String::new()
            }
            ("FT", "") => format!("FT{};", u8::from(self.split)),
            ("FT", "0" | "1") => {
                self.split = value == "1";
                String::new()
            }
            // Każde ustawienie `FR` kończy split; cyfra nie ma znaczenia.
            ("FR", "0" | "1") => {
                self.split = false;
                String::new()
            }
            ("AB", "2" | "5") if k4 => {
                self.hz.swap(0, 1);
                if value == "5" {
                    self.mode.swap(0, 1);
                    self.data.swap(0, 1);
                }
                String::new()
            }
            ("TQ", "" | "X") => format!("TQ{value}{};", u8::from(self.tx)),
            ("TX", "") => {
                self.tx = true;
                String::new()
            }
            ("RX", "") => {
                self.tx = false;
                String::new()
            }
            ("SM", "") => "SM0005;".to_string(),
            ("SM", "H") if k4 => "SMH-073;".to_string(),
            ("PO", "") => "PO050;".to_string(),
            ("BW", "") => format!("BW{mark}0240;"),
            ("BW", _) => String::new(),
            ("RO", _) => {
                self.offset = value.parse().ok()?;
                String::new()
            }
            ("PI", _) if k4 => String::new(),
            ("IF", "") if self.late_offset > 0 => {
                self.late_offset -= 1;
                let now = self.clone();
                self.late_offset = 0;
                self.rit = false;
                self.offset = 0;
                let reply = self.elecraft(name, value, b_side);
                *self = now;
                return reply;
            }
            ("IF", "") => format!(
                "IF{:011}     {:+05}{}{} 00{}{}0{}{}001 ;",
                self.hz[0],
                self.offset,
                u8::from(self.rit),
                u8::from(self.xit),
                u8::from(self.tx),
                self.mode[0],
                0,
                u8::from(self.split)
            ),
            _ => return None,
        })
    }
}
