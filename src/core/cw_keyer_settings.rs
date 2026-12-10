// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Ustawienia klucza CW zapisywane w konfiguracji stacji — same typy serde (D-29,
//! `v1.5.0` #2). Klucz działający w tle (`cat::cw_keyer`) re-eksportuje je bez zmian.

use serde::{Deserialize, Serialize};

/// Rodzaj klucza CW.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CwKeyerKind {
    #[default]
    WinKeyer,
    /// Kluczowanie linią DTR portu szeregowego.
    SerialDtr,
    /// Kluczowanie linią RTS portu szeregowego.
    SerialRts,
    /// `send_morse` przez rigctld (radio nadaje tekst swoim kluczem).
    Hamlib,
    /// Enkoder CW radia SDR przez aktywne połączenie TCI (`cw_macros`).
    Tci,
    /// Enkoder CWX radia FlexRadio przez aktywne połączenie SmartSDR (`cwx send`).
    FlexCwx,
}

impl CwKeyerKind {
    pub const ALL: [Self; 6] = [
        Self::WinKeyer,
        Self::SerialDtr,
        Self::SerialRts,
        Self::Hamlib,
        Self::Tci,
        Self::FlexCwx,
    ];

    /// Klucz nadaje przez aktywne połączenie CAT radia (bez własnego portu).
    pub const fn uses_cat_runtime(self) -> bool {
        matches!(self, Self::Tci | Self::FlexCwx)
    }

    /// Klucz potrzebuje portu szeregowego z ustawień.
    pub const fn needs_port(self) -> bool {
        matches!(self, Self::WinKeyer | Self::SerialDtr | Self::SerialRts)
    }
}

/// Ustawienia klucza zapisywane w konfiguracji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CwKeyerSettings {
    pub kind: CwKeyerKind,
    /// Port szeregowy WinKeyera albo kluczowanej linii, np. `COM5` lub `/dev/ttyUSB0`.
    pub port: String,
    pub wpm: u8,
    pub sidetone_hz: u16,
    /// Kluczowanie linią: druga linia portu (RTS przy DTR, DTR przy RTS) jako PTT.
    pub line_ptt: bool,
    /// Wyprzedzenie PTT przed pierwszym elementem (kluczowanie linią), najwyżej
    /// [`MAX_PTT_LEAD_MS`].
    #[serde(deserialize_with = "deserialize_ptt_lead_ms")]
    pub ptt_lead_ms: u16,
    /// Opóźnienie zwolnienia PTT po ostatnim elemencie (kluczowanie linią), najwyżej
    /// [`MAX_PTT_TAIL_MS`].
    #[serde(deserialize_with = "deserialize_ptt_tail_ms")]
    pub ptt_tail_ms: u16,
    /// Tryb „klucz samodzielny” (D-02): nadawanie CW bez radia w `CatRuntime`. Domyślnie
    /// wyłączony; GUI włącza go dopiero po potwierdzeniu ostrzeżenia, że program nie
    /// sprawdza wtedy pasma, trybu ani blokad radia przez CAT.
    pub standalone_key: bool,
}

/// Najdłuższe wyprzedzenie PTT (taki sam limit jak w oknie terminala CW).
pub const MAX_PTT_LEAD_MS: u16 = 500;
/// Najdłuższy ogon PTT (taki sam limit jak w oknie terminala CW).
pub const MAX_PTT_TAIL_MS: u16 = 2000;

/// Wartość z pliku konfiguracji jest ograniczana przy wczytaniu: ręcznie wpisane 65 535 ms
/// trzymałoby nadajnik na PTT ponad minutę (B-06).
fn deserialize_ptt_lead_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(u16::deserialize(d)?.min(MAX_PTT_LEAD_MS))
}

fn deserialize_ptt_tail_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(u16::deserialize(d)?.min(MAX_PTT_TAIL_MS))
}

impl Default for CwKeyerSettings {
    fn default() -> Self {
        Self {
            kind: CwKeyerKind::WinKeyer,
            port: String::new(),
            wpm: 24,
            sidetone_hz: 700,
            line_ptt: false,
            ptt_lead_ms: 50,
            ptt_tail_ms: 150,
            standalone_key: false,
        }
    }
}
