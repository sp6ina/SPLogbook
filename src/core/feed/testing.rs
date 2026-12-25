// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zegar przestawiany ręcznie i serwer HTTP na `127.0.0.1` dla testów źródeł danych.

use super::{FeedClock, Moment};
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 2026-12-25 02:48:00 UTC — chwila pobrania próbek NOAA.
pub const SAMPLE_TIME: i64 = 1_798_166_880;

pub struct ManualClock(Mutex<Moment>);

impl ManualClock {
    pub fn at(unix: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Moment {
            unix,
            mono: Duration::from_secs(1000),
        })))
    }

    pub fn advance(&self, secs: u64) {
        let mut now = self.0.lock().unwrap();
        now.unix += i64::try_from(secs).unwrap();
        now.mono += Duration::from_secs(secs);
    }

    /// Przestawia zegar komputera; czas od startu programu biegnie dalej.
    pub fn set_wall(&self, unix: i64) {
        self.0.lock().unwrap().unix = unix;
    }

    /// Program uruchomiony ponownie: czas od startu liczy się od zera.
    pub fn restart(&self) {
        self.0.lock().unwrap().mono = Duration::ZERO;
    }
}

impl FeedClock for ManualClock {
    fn now(&self) -> Moment {
        *self.0.lock().unwrap()
    }
}

/// Jedna przygotowana odpowiedź.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Zapowiedziana długość inna niż prawdziwa (ucięta odpowiedź).
    pub announced: Option<usize>,
}

impl Reply {
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self::status("200 OK", body)
    }

    pub fn status(status: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            announced: None,
        }
    }

    #[must_use]
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

type Answer = Box<dyn Fn(&str) -> Reply + Send>;

/// Serwer HTTP na `127.0.0.1`; zapamiętuje nagłówki żądań.
pub struct LocalServer {
    pub url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl LocalServer {
    pub fn start(answer: impl Fn(&str) -> Reply + Send + 'static) -> Self {
        let answer: Answer = Box::new(answer);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buffer = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buffer[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let reply = answer(&head);
                seen.lock().unwrap().push(head);
                let mut out = format!("HTTP/1.1 {}\r\nConnection: close\r\n", reply.status);
                for (name, value) in &reply.headers {
                    let _ = write!(out, "{name}: {value}\r\n");
                }
                let length = reply.announced.unwrap_or(reply.body.len());
                let _ = write!(out, "Content-Length: {length}\r\n\r\n");
                let _ = stream.write_all(out.as_bytes());
                let _ = stream.write_all(&reply.body);
            }
        });
        Self { url, requests }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    /// Adres, pod którym nikt nie słucha.
    pub fn closed_port() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }
}
