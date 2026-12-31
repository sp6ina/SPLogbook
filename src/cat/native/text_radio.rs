// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Atrapa radia o protokole tekstowym (Kenwood, Yaesu, Elecraft) do testów sterowników.
//!
//! Pamięta ustawienia i odpowiada na pytania, tak jak radio. Osobno zapisuje, co program
//! ustawił (`set`), a o co zapytał (`asked`). Nie dotyka portu ani sieci.

use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Default)]
pub(crate) struct TextRadio {
    /// Przedrostek pytania i cała odpowiedź radia.
    pub(crate) values: Vec<(&'static str, String)>,
    /// Ustawienie jest potwierdzane tą samą ramką (Kenwood z `AI2;`).
    pub(crate) echoes: bool,
    /// Początki poleceń, na które radio odpowiada `?;`.
    pub(crate) refuses: Vec<&'static str>,
    /// Ramki, które radio wysyła samo zaraz po włączeniu powiadomień.
    pub(crate) news: &'static str,
    /// Po ramce programu odpowiedź na pytanie zmienia się na podaną.
    pub(crate) after: Vec<(&'static str, &'static str, &'static str)>,
    pub(crate) set: Vec<String>,
    pub(crate) asked: Vec<String>,
}

pub(crate) type SharedRadio = Arc<Mutex<TextRadio>>;

pub(crate) fn lock(radio: &SharedRadio) -> MutexGuard<'_, TextRadio> {
    radio.lock().unwrap()
}

impl TextRadio {
    fn with(values: &[(&'static str, &str)]) -> Self {
        Self {
            values: values.iter().map(|(k, v)| (*k, (*v).to_string())).collect(),
            ..Self::default()
        }
    }

    pub(crate) fn kenwood_ts590() -> Self {
        Self {
            echoes: true,
            ..Self::with(&[
                ("AI", "AI0;"),
                ("ID", "ID021;"),
                ("FA", "FA00014074000;"),
                ("FB", "FB00014074000;"),
                ("MD", "MD2;"),
                ("FR", "FR0;"),
                ("FT", "FT0;"),
                ("PC", "PC100;"),
                ("RT", "RT0;"),
                ("XT", "XT0;"),
                ("SM0", "SM00015;"),
                ("IF", "IF00014074000     +000000000020000000;"),
            ])
        }
    }

    /// TS-890S bez echa ustawień.
    pub(crate) fn kenwood_ts890() -> Self {
        Self::with(&[
            ("AI", "AI0;"),
            ("ID", "ID024;"),
            ("FA", "FA00014074000;"),
            ("FB", "FB00014074000;"),
            ("OM0", "OM02;"),
            ("OM1", "OM12;"),
            ("FR", "FR0;"),
            ("FT", "FT0;"),
            ("TB", "TB0;"),
            ("SM", "SM0015;"),
        ])
    }

    /// FT-891 (z `ID0650;`); `IF;` ma tu 25 znaków.
    pub(crate) fn yaesu() -> Self {
        Self::with(&[
            ("ID", "ID0650;"),
            ("FA", "FA014074000;"),
            ("FB", "FB014074000;"),
            ("MD0", "MD02;"),
            ("MD1", "MD12;"),
            ("VS", "VS0;"),
            ("ST", "ST0;"),
            ("FT", "FT0;"),
            ("FR", "FR00;"),
            ("TX", "TX0;"),
            ("PC", "PC100;"),
            ("SM0", "SM00120;"),
            ("IF", "IF001014074000+000000200000;"),
        ])
    }

    pub(crate) fn elecraft() -> Self {
        Self::with(&[
            ("AI", "AI0;"),
            ("ID", "ID017;"),
            ("FA", "FA00014074000;"),
            ("FB", "FB00007074000;"),
            ("MD", "MD2;"),
            ("MD$", "MD$2;"),
            ("DT", "DT0;"),
            ("DT$", "DT$0;"),
            ("FR", "FR0;"),
            ("FT", "FT0;"),
            ("TQ", "TQ0;"),
            ("PC", "PC100;"),
            ("SM", "SM0012;"),
            ("OM", "OMAP1S;"),
            ("PING", "PONG;"),
        ])
    }

    /// Zmienia odpowiedź na jedno pytanie.
    pub(crate) fn value(&mut self, prefix: &str, answer: &str) {
        for (key, value) in &mut self.values {
            if *key == prefix {
                *value = answer.to_string();
                return;
            }
        }
        panic!("the radio does not know {prefix}");
    }

    /// Zapomina ramki z łączenia: dalej liczy się tylko to, co robi test.
    pub(crate) fn forget_frames(&mut self) {
        self.set.clear();
        self.asked.clear();
    }

    fn hear(&mut self, frame: &str) -> String {
        let body = frame.trim_end_matches(';');
        let key = self
            .values
            .iter()
            .map(|(key, _)| *key)
            .filter(|key| body.starts_with(key))
            .max_by_key(|key| key.len());
        let action = matches!(body, "RC" | "RX" | "TX") && key.is_none();
        let question = key == Some(body)
            || !action && body.chars().all(|c| c.is_ascii_uppercase() || c == '$');
        if question {
            self.asked.push(frame.to_string());
        } else if !body.starts_with("AI") {
            // Włączenie powiadomień należy do łączenia, a nie do ustawień z testu.
            self.set.push(frame.to_string());
        }
        if self.refuses.iter().any(|start| frame.starts_with(start)) {
            return "?;".to_string();
        }
        let Some(key) = key else {
            self.follow(frame);
            // Yaesu włącza powiadomienia bez odpowiedzi.
            let on = body.starts_with("AI");
            return if on {
                std::mem::take(&mut self.news).to_string()
            } else {
                String::new()
            };
        };
        if question {
            let known = self.values.iter().find(|(known, _)| *known == body);
            return known.map(|(_, answer)| answer.clone()).unwrap_or_default();
        }
        self.value(key, frame);
        self.follow(frame);
        if body.starts_with("AI") {
            return format!("{frame}{}", std::mem::take(&mut self.news));
        }
        if self.echoes {
            frame.to_string()
        } else {
            String::new()
        }
    }

    fn follow(&mut self, frame: &str) {
        for (cause, prefix, answer) in self.after.clone() {
            if cause == frame {
                self.value(prefix, answer);
            }
        }
    }
}

/// Podłącza radio do drugiego końca łącza i oddaje jego stan testowi.
pub(crate) fn attach<S>(io: S, radio: TextRadio) -> SharedRadio
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let radio = Arc::new(Mutex::new(radio));
    let shared = Arc::clone(&radio);
    tokio::spawn(async move {
        serve(io, &shared).await;
    });
    radio
}

/// Odpowiada, dopóki program nie zamknie łącza.
pub(crate) async fn serve<S: AsyncRead + AsyncWrite + Unpin>(mut io: S, radio: &SharedRadio) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 256];
    while let Ok(n @ 1..) = io.read(&mut chunk).await {
        buffer.extend_from_slice(&chunk[..n]);
        while let Some(end) = buffer.iter().position(|byte| *byte == b';') {
            let frame: Vec<u8> = buffer.drain(..=end).collect();
            let answer = lock(radio).hear(&String::from_utf8(frame).unwrap());
            if io.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}
