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
    for line in input.hub.tx.report_lines() {
        let _ = writeln!(raw, "{line}");
    }
    let _ = writeln!(raw);

    // `10B.1a` (`C-03`): hosty bieżącej konfiguracji i wszystkie zapamiętane przez rejestr
    // buforów (bufor przeżywa zmianę konfiguracji — O4).
    let mut hidden_hosts = configured_hidden_hosts(input.rigs);
    hidden_hosts.extend(input.frames.hidden_hosts.iter().cloned());
    for rig in input.rigs {
        let (backend, model, transport, _) = describe(&rig.backend);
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

/// Hosty sieciowe z konfiguracji radiów, niewidoczne według polityki O8 (znormalizowane:
/// bez spacji i nawiasów `[`/`]`). Rejestr buforów zapamiętuje je przy każdym starcie
/// środowiska CAT (`10B.1a`, `C-03`).
#[must_use]
pub fn configured_hidden_hosts(rigs: &[RigConfig]) -> Vec<String> {
    rigs.iter()
        .filter_map(|rig| describe(&rig.backend).3)
        .map(|host| normalize_host(&host).to_string())
        .filter(|host| !host.is_empty() && !host_is_visible(host))
        .collect()
}

fn normalize_host(host: &str) -> &str {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        // `10B.1g` (`R2-02`): kropka końcowa DNS to ta sama nazwa.
        .trim_end_matches('.')
}

/// Redakcja D-18 całego tekstu raportu (kroki 1–4 z opisu modułu).
///
/// `10B.1a`: hosty z konfiguracji bez rozróżniania wielkości liter i po normalizacji
/// (`C-03`), ogólne wzorce `scheme://host[:port]` i `fqdn:port` (`C-03`), logowanie KNS w
/// całym tekście (`C-01`) i poprawiony parser adresów IP (`C-02`).
#[must_use]
pub fn redact_report(text: &str, redactor: &Redactor, hidden_hosts: &[String]) -> String {
    let mut hosts: Vec<&str> = hidden_hosts
        .iter()
        .map(|h| normalize_host(h))
        .filter(|h| !h.is_empty())
        .collect();
    hosts.sort_by_key(|h| std::cmp::Reverse(h.len()));
    hosts.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut out = text.to_string();
    for host in hosts {
        out = replace_ignore_ascii_case(&out, host, HOST_PLACEHOLDER);
    }
    let out = crate::cat::frame_log::redact_kns_login(out);
    let out = redactor.redact(&out);
    let out = redact_keys(&out, REPORT_LOCATION_KEYS);
    let out = redact_dns_names(&out);
    redact_ip_addresses(&out)
}

/// Zamiana wszystkich wystąpień `needle` bez rozróżniania wielkości liter ASCII (nazwy DNS).
fn replace_ignore_ascii_case(haystack: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    // Małe litery ASCII mają tę samą długość bajtową — indeksy wspólne z oryginałem.
    let lower = haystack.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(found) = lower[pos..].find(&needle) {
        let start = pos + found;
        out.push_str(&haystack[pos..start]);
        out.push_str(with);
        pos = start + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

/// Rozszerzenia plików, które w `nazwa.roz:N` oznaczają miejsce w pliku (np. komunikat
/// paniki `hub.rs:120`), a nie nazwę DNS z portem.
const FILE_EXTENSIONS: &[&str] = &[
    "rs", "toml", "json", "txt", "log", "adi", "adif", "adx", "db", "cfg", "ini", "xml", "csv",
    "yaml", "yml", "md", "exe", "dll", "so", "py", "js", "html", "lock",
];

/// Ogólne wzorce nazw DNS w tekście raportu (`10B.1a`, `C-03`), także spoza konfiguracji
/// (np. stara nazwa z bufora, nazwa z wykrywania FlexRadio, przekierowanie WebSocket):
/// * `scheme://host[:port]` — host niebędący adresem IP ani `localhost` → [`HOST_PLACEHOLDER`];
/// * `fqdn:port` — co najmniej dwie etykiety, ostatnia alfabetyczna (≥ 2 znaki, nie
///   rozszerzenie pliku), port 1–5 cyfr, niepoprzedzone ścieżką ani słowem.
///
/// Porty szeregowe (`COM3`, `/dev/ttyUSB0`), częstotliwości (`14.074000`), czasy i znaki
/// (`SP6INA/P`) nie pasują do żadnego wzorca. Adresy IP redaguje [`redact_ip_addresses`].
#[must_use]
pub fn redact_dns_names(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_label = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !is_label(bytes[i]) || (i > 0 && (is_label(bytes[i - 1]) || bytes[i - 1] == b'.')) {
            i += 1;
            continue;
        }
        // Kandydat na nazwę: etykiety rozdzielone kropkami.
        let mut end = i;
        while end < bytes.len() && (is_label(bytes[end]) || bytes[end] == b'.') {
            end += 1;
        }
        let name = text[i..end].trim_end_matches('.');
        let name_end = i + name.len();
        let after_scheme = text[..i].ends_with("://");
        let prefix = if i > 0 { bytes[i - 1] } else { b' ' };
        // `10B.1g` (`R2-02`): port stoi za kropką końcową DNS (`fqdn.:4532`).
        let port_len = bytes[end..].strip_prefix(b":").map_or(0, |rest| {
            rest.iter().take_while(|b| b.is_ascii_digit()).count()
        });
        let has_port = (1..=5).contains(&port_len)
            && !bytes
                .get(end + 1 + port_len)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'.');
        let hide = if after_scheme {
            is_dns_name(name, false)
        } else {
            has_port && !matches!(prefix, b'/' | b'\\' | b'_') && is_dns_name(name, true)
        };
        if hide {
            out.push_str(&text[copied..i]);
            out.push_str(HOST_PLACEHOLDER);
            copied = if has_port { end } else { name_end };
        }
        i = end.max(i + 1);
    }
    out.push_str(&text[copied..]);
    out
}

/// Czy `name` jest nazwą DNS do ukrycia (nie IP, nie `localhost`). `need_fqdn`: co najmniej
/// dwie etykiety, ostatnia alfabetyczna (≥ 2 znaki) i niebędąca rozszerzeniem pliku.
fn is_dns_name(name: &str, need_fqdn: bool) -> bool {
    if name.is_empty() || name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok() {
        return false;
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels
        .iter()
        .any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-'))
    {
        return false;
    }
    if !need_fqdn {
        // Host w URL-u: wystarczy, że to nie jest sam numer (np. część adresu IP).
        return !name.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    }
    let Some(tld) = labels.last().filter(|_| labels.len() >= 2) else {
        return false;
    };
    tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_alphabetic())
        && !FILE_EXTENSIONS
            .iter()
            .any(|ext| tld.eq_ignore_ascii_case(ext))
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
    let host = normalize_host(host);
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
        rest = &tail[end..];
        let word_follows = rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        redact_address_run(token, glued, word_follows, &mut out);
    }
    out.push_str(rest);
    out
}

/// Najdłuższy fragment oceniany jako adres: IPv6 z adresem IPv4 (45 znaków), port i zapas.
/// Ogranicza pracę przy długich ciągach znaków adresowych.
const MAX_ADDRESS_LEN: usize = 60;

/// Ciąg znaków adresowych (`[0-9a-fA-F.:]`). `10B.1a` (`C-02`), `10B.1g` (`R2-01`): adres może
/// zaczynać się na początku ciągu (o ile nie jest doklejony do słowa — `glued`), po `:`
/// (`peer:203.0.113.5`) albo od `::` (`x::ffff:203.0.113.5`), a za nim może stać dowolny tekst
/// (`203.0.113.5:connection refused`, `203.0.113.5:4532:eof`). W `:::` pierwszy dwukropek jest
/// separatorem. `word_follows` — za ciągiem stoi litera, cyfra albo `_`. Pętla bez rekursji.
fn redact_address_run(token: &str, glued: bool, word_follows: bool, out: &mut String) {
    let free = !glued && !word_follows;
    let mut rest = token;
    let mut glued = glued;
    while let Some(first) = rest.chars().next() {
        let triple = rest.starts_with(":::");
        let ipv6_start = !triple && rest.starts_with("::");
        if (!glued || ipv6_start)
            && let Some((len, rendered)) =
                leading_address(rest, free && rest.len() == token.len(), word_follows)
        {
            out.push_str(&rendered);
            rest = &rest[len..];
            glued = true;
            continue;
        }
        let skipped = if ipv6_start {
            2
        } else if first == ':' || (first == '.' && !glued) {
            1
        } else {
            rest.find(':').unwrap_or(rest.len())
        };
        out.push_str(&rest[..skipped]);
        rest = &rest[skipped..];
        glued = first != ':' && first != '.';
    }
}

/// Adres IP (ew. z portem) na początku `rest`: długość i treść po redakcji. Wygrywa najdłuższy
/// fragment, który kończy się z końcem ciągu, przed `:` albo na `::`. `whole` — `rest` to cały
/// ciąg bez słowa po żadnej stronie; w pozostałych przypadkach adres musi mieć cyfrę, inaczej
/// ścieżka `RigError::Connect` (`::C`) wyglądałaby jak IPv6.
fn leading_address(rest: &str, whole: bool, word_follows: bool) -> Option<(usize, String)> {
    let last = rest.rsplit(':').next().unwrap_or(rest);
    // `…:c` + `onnection`: ostatni człon należy do słowa, nie do adresu.
    let last_is_word =
        word_follows && !last.is_empty() && last.bytes().all(|b| b.is_ascii_alphabetic());
    for end in (1..=rest.len().min(MAX_ADDRESS_LEN)).rev() {
        let candidate = &rest[..end];
        let complete = end == rest.len();
        let boundary = if complete {
            !last_is_word
        } else {
            rest[end..].starts_with(':') || candidate.ends_with("::")
        };
        if boundary
            && ((whole && complete) || candidate.bytes().any(|b| b.is_ascii_digit()))
            && let Some(rendered) = address_token(candidate)
        {
            return Some((end, rendered));
        }
    }
    // `203.0.113.5abc`, `203.0.113.5.Disconnected`: adres IPv4 sklejony z dalszym tekstem.
    let digits = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    let ipv4 = rest[..digits].trim_end_matches('.');
    let ip = ipv4.parse::<Ipv4Addr>().ok()?;
    Some((ipv4.len(), hidden_or(ipv4, IpAddr::V4(ip)).to_string()))
}

/// Token adresu: `Some` z treścią po redakcji (adres widoczny zostaje), `None` — to nie
/// adres IP. `10B.1a` (`C-02`): najpierw cały token (`2001:db8:1234::` nie traci `::`),
/// potem bez końcowych `.` i pojedynczego `:`, na końcu `adres:port` z dowolnym adresem
/// (`203.0.113.5:4532`, `::ffff:203.0.113.5:4992`).
fn address_token(token: &str) -> Option<String> {
    if let Ok(ip) = token.parse::<IpAddr>() {
        return Some(hidden_or(token, ip).to_string());
    }
    let mut trimmed = token.trim_end_matches('.');
    if trimmed.ends_with(':') && !trimmed.ends_with("::") {
        trimmed = trimmed[..trimmed.len() - 1].trim_end_matches('.');
    }
    let suffix = &token[trimmed.len()..];
    if trimmed.len() < token.len()
        && let Ok(ip) = trimmed.parse::<IpAddr>()
    {
        return Some(format!("{}{suffix}", hidden_or(trimmed, ip)));
    }
    if let Some((host, port)) = trimmed.rsplit_once(':')
        && !port.is_empty()
        && port.len() <= 5
        && port.chars().all(|c| c.is_ascii_digit())
        && let Ok(ip) = host.parse::<IpAddr>()
    {
        return Some(format!("{}:{port}{suffix}", hidden_or(host, ip)));
    }
    None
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
