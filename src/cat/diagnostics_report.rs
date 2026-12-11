// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Raport diagnostyki CAT (D-17/D-18, `v1.5.0` #9).
//!
//! [`build_report`] składa **jeden** gotowy, zredagowany tekst UTF-8: dokładnie ten ciąg GUI
//! pokazuje w podglądzie, kopiuje do schowka i zapisuje do pliku (O11). Redakcja (O7/O8):
//!
//! 1. hosty z konfiguracji radiów, które nie są widoczne według polityki O8 (publiczne IP,
//!    nazwy DNS), są zastępowane w całym tekście przez [`HOST_PLACEHOLDER`] (także w
//!    komunikatach błędów, np. `cannot connect to radio.example.com:4992`);
//! 2. [`Redactor::redact`] z raportów awarii D-36: katalog domowy i nazwa użytkownika
//!    w ścieżkach, hasła, tokeny, klucze API, `Authorization`, lokalizacja i QTH;
//! 3. lokalne reguły raportu CAT: `grid=` / `grid:` (globalne listy bez zmian);
//! 4. adresy IP w treści: loopback, RFC 1918, link-local, ULA i adres nieokreślony zostają,
//!    pozostałe (także IPv4-mapped IPv6 `::ffff:8.8.8.8`) → [`HOST_PLACEHOLDER`].
//!
//! Ramka logowania Kenwood LAN jest redagowana już u źródła (`##ID[REDACTED];`, moduł
//! [`crate::cat::frame_log`]). Własny znak i nick z protokołu Flex nie są redagowane (O9).

use crate::cat::frame_log::FrameLogSnapshot;
use crate::cat::hub::RigHubSnapshot;
use crate::core::build_info::BuildIdentity;
use crate::core::cat_config::{
    ElecraftTransportConfig, FlexRadioConnectionConfig, KenwoodTransportConfig, RigBackendConfig,
    RigConfig,
};
use crate::core::crash_report::Redactor;
use crate::core::redact::redact_keys;
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Zastępnik adresu sieciowego niewidocznego według polityki O8.
pub const HOST_PLACEHOLDER: &str = "[HOST]";

/// Lokalne klucze lokalizacji raportu CAT (O7; uzupełnienie `LOCATION_KEYS`).
const REPORT_LOCATION_KEYS: &[&[u8]] = &[b"grid=", b"grid:", b"grid\":"];

/// Dane wejściowe raportu (wszystko odczytane z migawek — bez blokad w GUI).
pub struct ReportInput<'a> {
    pub identity: &'a BuildIdentity,
    /// Nazwa systemu w chwili eksportu ([`os_description`]).
    pub os: String,
    pub generated_utc: jiff::Timestamp,
    /// Konfiguracja radiów stacji (model, backend, transport, interwał odpytywania).
    pub rigs: &'a [RigConfig],
    /// Migawka huba: stan usług radiowych i arbitra TX.
    pub hub: &'a RigHubSnapshot,
    /// Migawka buforów ramek (pełna, niezależna od filtra widoku).
    pub frames: &'a FrameLogSnapshot,
}

/// Składa i redaguje raport. Wynik to dokładnie treść pliku `.txt`.
#[must_use]
pub fn build_report(input: &ReportInput<'_>, redactor: &Redactor) -> String {
    let mut raw = String::new();
    let id = input.identity;
    let _ = writeln!(raw, "SPLogbook — CAT diagnostics report");
    let _ = writeln!(
        raw,
        "Version: {} ({}{}, {:?})",
        id.package_version,
        id.git_commit_short,
        if id.git_dirty { ", dirty" } else { "" },
        id.profile
    );
    let _ = writeln!(raw, "Target: {}/{}", id.target_os, id.target_arch);
    let _ = writeln!(raw, "OS: {}", input.os);
    let _ = writeln!(raw, "Generated (UTC): {}", input.generated_utc);
    let started = input
        .frames
        .started_utc
        .map_or_else(|| "—".to_string(), |t| t.to_string());
    let _ = writeln!(
        raw,
        "Capture: started {started}, {}",
        if input.frames.enabled {
            "recording"
        } else {
            "paused"
        }
    );
    let _ = writeln!(raw, "TX arbiter: {}", input.hub.tx_state);
    let _ = writeln!(raw);

    let mut hidden_hosts = Vec::new();
    for rig in input.rigs {
        let (backend, model, transport, host) = describe(&rig.backend);
        if let Some(host) = host
            && !host_is_visible(&host)
        {
            hidden_hosts.push(host);
        }
        let _ = writeln!(raw, "== Rig {} ({})", rig.id, rig.display_name);
        let _ = writeln!(raw, "Backend: {backend}; model: {model}");
        let _ = writeln!(raw, "Transport: {transport}");
        let _ = writeln!(
            raw,
            "Poll interval: {} ms; enabled: {}",
            rig.poll_interval_ms, rig.enabled
        );
        match input.hub.rigs.get(&rig.id) {
            Some(session) => {
                let _ = writeln!(
                    raw,
                    "Session: {} (session {}, state {}), freshness {:?}, TX watchdog expired: {}",
                    session.lifecycle,
                    session.session_generation,
                    session.state_generation,
                    session.freshness,
                    session.tx_watchdog_expired
                );
                let _ = writeln!(raw, "Capabilities: {:?}", session.capabilities);
                if let Some(error) = &session.last_error {
                    let _ = writeln!(raw, "Last error: {error}");
                }
            }
            None => {
                let _ = writeln!(raw, "Session: not running");
            }
        }
        let _ = writeln!(raw);
    }

    for frames in &input.frames.rigs {
        let s = frames.stats;
        let _ = writeln!(raw, "== Frames {}", frames.rig_id);
        let _ = writeln!(
            raw,
            "TX {} / RX {} / ERR {} / EVENT {}; poll timeouts {}; reconnects {}; dropped {}; truncated {}",
            s.tx, s.rx, s.err, s.event, s.timeouts, s.reconnects, s.dropped, s.truncated
        );
        for entry in &frames.entries {
            let _ = writeln!(
                raw,
                "{} +{:.3}s {:<5} {:>5} B  {}",
                entry.utc,
                entry.since_start.as_secs_f64(),
                entry.direction.tag(),
                entry.len,
                entry.text
            );
        }
        let _ = writeln!(raw);
    }
    redact_report(&raw, redactor, &hidden_hosts)
}

/// Redakcja D-18 całego tekstu raportu (kroki 1–4 z opisu modułu).
#[must_use]
pub fn redact_report(text: &str, redactor: &Redactor, hidden_hosts: &[String]) -> String {
    let mut hosts: Vec<&String> = hidden_hosts.iter().filter(|h| !h.is_empty()).collect();
    hosts.sort_by_key(|h| std::cmp::Reverse(h.len()));
    let mut out = text.to_string();
    for host in hosts {
        out = out.replace(host.as_str(), HOST_PLACEHOLDER);
    }
    let out = redactor.redact(&out);
    let out = redact_keys(&out, REPORT_LOCATION_KEYS);
    redact_ip_addresses(&out)
}

/// Backend, model, opis transportu i (dla sieci) host z konfiguracji radia.
fn describe(config: &RigBackendConfig) -> (&'static str, String, String, Option<String>) {
    let net = |host: &str, port: u16| (format!("TCP {host}:{port}"), Some(host.to_string()));
    let serial = |port: &str, baud: u32| (format!("serial {port} @ {baud} bps"), None);
    let (backend, model, (transport, host)) = match config {
        RigBackendConfig::Hamlib(c) => {
            ("Hamlib rigctld", c.rig_model.clone(), net(&c.host, c.port))
        }
        RigBackendConfig::Flrig(c) => ("FLRig XML-RPC", "—".to_string(), net(&c.host, c.port)),
        RigBackendConfig::Tci(c) => ("TCI WebSocket", "—".to_string(), net(&c.host, c.port)),
        RigBackendConfig::Icom(c) => (
            "Icom CI-V",
            format!("{} (CI-V 0x{:02X})", c.model, c.civ_address),
            serial(&c.port_name, c.baud_rate),
        ),
        RigBackendConfig::Kenwood(c) => (
            "Kenwood",
            c.model.clone(),
            match &c.transport {
                KenwoodTransportConfig::Serial {
                    port_name,
                    baud_rate,
                } => serial(port_name, *baud_rate),
                KenwoodTransportConfig::Lan { host, port } => net(host, *port),
            },
        ),
        RigBackendConfig::Yaesu(c) => ("Yaesu", c.model.clone(), serial(&c.port_name, c.baud_rate)),
        RigBackendConfig::Elecraft(c) => (
            "Elecraft",
            c.model.clone(),
            match &c.transport {
                ElecraftTransportConfig::Serial {
                    port_name,
                    baud_rate,
                } => serial(port_name, *baud_rate),
                ElecraftTransportConfig::Tcp { host, port } => net(host, *port),
            },
        ),
        RigBackendConfig::FlexRadio(c) => (
            "FlexRadio SmartSDR",
            c.model.clone().unwrap_or_else(|| "—".to_string()),
            match &c.connection {
                FlexRadioConnectionConfig::AutoDiscovery => ("auto-discovery".to_string(), None),
                FlexRadioConnectionConfig::Manual { host, port } => net(host, *port),
            },
        ),
    };
    (backend, model, transport, host)
}

/// Polityka O8 dla hosta z konfiguracji: adres IP według [`ip_is_visible`], `localhost`
/// widoczny, każda inna nazwa (DNS) ukryta.
#[must_use]
pub fn host_is_visible(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(ip_is_visible)
}

/// Adres widoczny w raporcie: loopback, sieci prywatne RFC 1918, link-local, ULA
/// i adres nieokreślony. IPv4-mapped IPv6 oceniany jak zawarty adres IPv4.
#[must_use]
pub fn ip_is_visible(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_visible(v4),
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map_or_else(|| ipv6_is_visible(v6), ipv4_is_visible),
    }
}

fn ipv4_is_visible(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

fn ipv6_is_visible(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xffc0) == 0xfe80 // link-local fe80::/10
        || (first & 0xfe00) == 0xfc00 // ULA fc00::/7
}

/// Zastępuje w tekście niewidoczne adresy IPv4 / IPv6 (także `adres:port`) przez
/// [`HOST_PLACEHOLDER`]. Ciągi przypominające adres, które się nie parsują (czasy
/// `19:23:57.123`, częstotliwości `14.074000`), zostają bez zmian.
#[must_use]
pub fn redact_ip_addresses(text: &str) -> String {
    let is_addr_char = |c: char| c.is_ascii_hexdigit() || c == '.' || c == ':';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_addr_char) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = tail.find(|c: char| !is_addr_char(c)).unwrap_or(tail.len());
        let token = &tail[..end];
        // Token nie może być doklejony do słowa (np. `ABC1.2.3.4`) — inaczej to nie adres.
        let glued = out
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        out.push_str(&if glued {
            token.to_string()
        } else {
            redact_address_token(token)
        });
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn redact_address_token(token: &str) -> String {
    let trimmed = token.trim_end_matches(['.', ':']);
    let suffix = &token[trimmed.len()..];
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return format!("{}{suffix}", hidden_or(trimmed, ip));
    }
    // `a.b.c.d:port`
    if let Some((host, port)) = trimmed.rsplit_once(':')
        && !port.is_empty()
        && port.chars().all(|c| c.is_ascii_digit())
        && let Ok(ip) = host.parse::<Ipv4Addr>()
    {
        return format!("{}:{port}{suffix}", hidden_or(host, IpAddr::V4(ip)));
    }
    token.to_string()
}

fn hidden_or(text: &str, ip: IpAddr) -> &str {
    if ip_is_visible(ip) {
        text
    } else {
        HOST_PLACEHOLDER
    }
}

/// Nazwa systemu w chwili eksportu (Linux: `PRETTY_NAME` z `/etc/os-release`).
#[must_use]
pub fn os_description() -> String {
    #[cfg(target_os = "linux")]
    if let Ok(release) = std::fs::read_to_string("/etc/os-release")
        && let Some(name) = release
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    {
        return format!("{name} ({})", std::env::consts::ARCH);
    }
    format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
}

/// Domyślna nazwa pliku raportu: `splogbook-cat-diagnostics-20261211T192357Z.txt`.
#[must_use]
pub fn report_file_name(utc: jiff::Timestamp) -> String {
    format!(
        "splogbook-cat-diagnostics-{}.txt",
        utc.strftime("%Y%m%dT%H%M%SZ")
    )
}

#[cfg(test)]
#[path = "diagnostics_report_tests.rs"]
mod tests;
