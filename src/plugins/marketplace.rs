// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Marketplace pluginów: katalog, pobieranie, instalacja i odinstalowywanie.
//!
//! Katalog może pochodzić ze zdalnego pliku `catalog.json` (GitHub raw) lub —
//! w trybie offline — z wbudowanego katalogu zapasowego. Instalacja zapisuje
//! skrypt `.rhai` do katalogu pluginów użytkownika, weryfikuje sumę kontrolną
//! SHA256 (gdy jest dostępna) i zapisuje boczny manifest `{id}.json` z wersją,
//! dzięki czemu aplikacja rozpoznaje zainstalowane wtyczki i dostępne aktualizacje.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Zdalny plik katalogu (spójny z kanałem auto-update w `cloud/updater.rs`).
const REMOTE_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/sp6ina/SPLogbook/main/plugins/catalog.json";

/// Dozwolone hosty HTTPS do pobierania wtyczek Marketplace.
pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "splogbook.org",
];

/// Początek ścieżki adresu wtyczki dla hostów, które obsługują wiele projektów (`10B.1h`,
/// `F-HIGH-16`): katalog nie może wskazać repozytorium innego niż oficjalne.
const ALLOWED_PATH_PREFIXES: &[(&str, &str)] = &[
    ("github.com", "/sp6ina/SPLogbook/"),
    ("raw.githubusercontent.com", "/sp6ina/SPLogbook/"),
    ("splogbook.org", "/plugins/"),
];

/// Hosty plików wydań GitHub: ścieżka nie wskazuje repozytorium, więc wolno do nich trafić
/// wyłącznie przekierowaniem z dozwolonego adresu `github.com`.
const REDIRECT_ONLY_HOSTS: &[&str] = &[
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Największy katalog wtyczek czytany z sieci.
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;

/// Waliduje adres pobierania wtyczki: wyłącznie HTTPS, bez `userinfo@`, bez adresów IP,
/// wyłącznie na domyślnym porcie 443, wyłącznie dla hostów z [`ALLOWED_DOWNLOAD_HOSTS`] i ścieżek
/// oficjalnego repozytorium. Hosty plików wydań GitHub są dozwolone tylko jako cel
/// przekierowania ([`validate_redirect_url`]).
pub fn validate_download_url(raw: &str) -> Result<reqwest::Url, MarketplaceError> {
    let url = validate_any_allowed_url(raw)?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if REDIRECT_ONLY_HOSTS.contains(&host.as_str()) {
        return Err(MarketplaceError::DisallowedPath(format!(
            "host plików wydań dozwolony tylko po przekierowaniu: {host}"
        )));
    }
    if let Some((_, prefix)) = ALLOWED_PATH_PREFIXES.iter().find(|(h, _)| *h == host)
        && !url.path().starts_with(prefix)
    {
        return Err(MarketplaceError::DisallowedPath(format!(
            "ścieżka spoza oficjalnego repozytorium: {}",
            url.path()
        )));
    }
    Ok(url)
}

/// Waliduje cel przekierowania: jak [`validate_download_url`], a ponadto hosty plików wydań
/// GitHub, do których prowadzą adresy `releases/download`.
pub fn validate_redirect_url(raw: &str) -> Result<reqwest::Url, MarketplaceError> {
    match validate_download_url(raw) {
        Ok(url) => Ok(url),
        Err(error) => {
            let url = validate_any_allowed_url(raw)?;
            let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
            if REDIRECT_ONLY_HOSTS.contains(&host.as_str()) {
                Ok(url)
            } else {
                Err(error)
            }
        }
    }
}

fn validate_any_allowed_url(raw: &str) -> Result<reqwest::Url, MarketplaceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MarketplaceError::MissingDownloadUrl);
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| MarketplaceError::DisallowedPath(format!("nieprawidłowy URL: {trimmed}")))?;
    if url.scheme() != "https" {
        return Err(MarketplaceError::DisallowedPath(format!(
            "wymagany schemat https://: {trimmed}"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(MarketplaceError::DisallowedPath(
            "niedozwolone dane uwierzytelniające w URL".to_string(),
        ));
    }
    if url.port().is_some() {
        return Err(MarketplaceError::DisallowedPath(
            "niedozwolony niestandardowy port w URL".to_string(),
        ));
    }
    let Some(host) = url.host_str() else {
        return Err(MarketplaceError::DisallowedPath(
            "brak hosta w URL".to_string(),
        ));
    };
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return Err(MarketplaceError::DisallowedPath(format!(
            "niedozwolony adres IP w URL: {host}"
        )));
    }
    if !ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
    {
        return Err(MarketplaceError::DisallowedPath(format!(
            "host spoza listy dozwolonych: {host}"
        )));
    }
    Ok(url)
}

/// Pojedynczy wpis katalogu marketplace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginCatalogEntry {
    /// Unikalny identyfikator (bez rozszerzenia), np. `pota-helper`.
    pub id: String,
    /// Czytelna nazwa wyświetlana w UI.
    pub name: String,
    pub description: String,
    /// Wersja semantyczna, np. `1.0.0`.
    pub version: String,
    pub author: String,
    /// Kategoria (filtrowanie w UI): `POTA`, `SOTA`, `CW`, `Contest`, `Rotor`, `Awards`, `DX`, `Digital`.
    pub category: String,
    /// Emoji/ikona katalogu.
    pub icon: String,
    /// Nazwa pliku skryptu `.rhai` (np. `pota_helper.rhai`).
    pub file: String,
    /// Adres pobrania skryptu (dla katalogu zdalnego).
    #[serde(default)]
    pub download_url: String,
    /// Oczekiwana suma kontrolna SHA256 (hex). Weryfikowana przy pobieraniu.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Minimalna wersja SPLogbook wymagana przez wtyczkę.
    #[serde(default)]
    pub min_version: Option<String>,
    /// Wbudowane źródło skryptu (tylko katalog zapasowy; nie serializowane).
    #[serde(skip)]
    pub source: Option<String>,
}

impl PluginCatalogEntry {
    /// Buduje wpis katalogu z wbudowanym źródłem (tryb offline).
    fn bundled(
        id: &str,
        name: &str,
        description: &str,
        version: &str,
        author: &str,
        category: &str,
        icon: &str,
        file: &str,
        source: &str,
    ) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            version: version.to_string(),
            author: author.to_string(),
            category: category.to_string(),
            icon: icon.to_string(),
            file: file.to_string(),
            download_url: String::new(),
            sha256: Some(crate::cloud::updater::sha256_hex(source.as_bytes())),
            min_version: None,
            source: Some(source.to_string()),
        }
    }
}

/// Stan instalacji wtyczki względem katalogu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStatus {
    NotInstalled,
    Installed { version: String },
    UpdateAvailable { installed: String, latest: String },
}

/// Wbudowany katalog zapasowy (offline). Skrypty są w pełni sandboxowane.
pub fn bundled_catalog() -> Vec<PluginCatalogEntry> {
    vec![
        PluginCatalogEntry::bundled(
            "pota-helper",
            "POTA Helper",
            "Rejestruje aktywacje Parks on the Air i przypomina o referencjach POTA.",
            "1.0.0",
            "SPLogbook",
            "POTA",
            "🌲",
            "pota_helper.rhai",
            r#"
// POTA Helper: notifies about contacts with a POTA reference.
fn on_startup() {
    log("POTA Helper ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    let reference = qso_field("pota_ref");
    if reference != "" {
        notify("POTA: " + call_sign + " @ " + reference);
        log("POTA QSO: " + call_sign + " -> " + reference);
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "sota-helper",
            "SOTA Helper",
            "Śledzi szczyty Summits on the Air i zapisuje referencje SOTA.",
            "1.0.0",
            "SPLogbook",
            "SOTA",
            "🗻",
            "sota_helper.rhai",
            r#"
// SOTA Helper: notifies about contacts with a SOTA reference.
fn on_startup() {
    log("SOTA Helper ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    let reference = qso_field("sota_ref");
    if reference != "" {
        notify("SOTA: " + call_sign + " @ " + reference);
        log("SOTA QSO: " + call_sign + " -> " + reference);
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "cw-macros",
            "CW Macros",
            "Próbuje nadać podziękowanie telegrafią po łączności CW. Wtyczki nie mogą nadawać, więc program odmawia i pokazuje powód.",
            "1.0.0",
            "SPLogbook",
            "CW",
            "⚡",
            "cw_macros.rhai",
            r#"
// CW Macros: sends a confirmation in CW after each QSO.
fn on_startup() {
    log("CW Macros ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    if mode == "CW" {
        send_cw(call_sign + " TU " + my_call() + " " + qso_field("rst_sent") + " 73");
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "contest-assistant",
            "Contest Assistant",
            "Zapisuje łączności w logu wtyczek i próbuje nadać raport telegrafią. Wtyczki nie mogą nadawać, więc program odmawia i pokazuje powód.",
            "1.0.0",
            "SPLogbook",
            "Contest",
            "🏁",
            "contest_assistant.rhai",
            r#"
// Contest Assistant — automatyczny raport kontestowy z numerem.
fn on_startup() {
    log("Contest Assistant ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    log("Kontest: " + call_sign + " na " + band + " (" + mode + ")");
    if mode == "CW" {
        send_cw("5NN %SERIAL%");
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "rotor-assistant",
            "Rotor Assistant",
            "Zapisuje spoty DX w logu wtyczek. Anteny nie obraca.",
            "1.0.0",
            "SPLogbook",
            "Rotor",
            "⌖",
            "rotor_assistant.rhai",
            r#"
// Rotor Assistant: turns the antenna towards spots and adds helper commands.
fn on_startup() {
    log("Rotor Assistant ready.");
}

fn on_dx_spot(spotter, dx_call, freq_khz, band, comment, is_ft8) {
    log("Spot DX: " + dx_call + " na " + band + " (od " + spotter + ")");
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "award-tracker",
            "Award Tracker",
            "Powiadamia o nowym kraju DXCC i zapisuje w logu wtyczek liczbę krajów zrobionych i potwierdzonych.",
            "1.0.0",
            "SPLogbook",
            "Awards",
            "🏆",
            "award_tracker.rhai",
            r#"
// Award Tracker: notifies about new DXCC entities and logs the award totals.
fn atno_text() {
    let texts = #{
        "pl": "🏆 ATNO! Nowy kraj DXCC: ",
        "en": "🏆 ATNO! New DXCC entity: ",
        "de": "🏆 ATNO! Neues DXCC-Gebiet: ",
        "fr": "🏆 ATNO ! Nouvelle entité DXCC : ",
        "es": "🏆 ¡ATNO! Nueva entidad DXCC: ",
        "it": "🏆 ATNO! Nuova entità DXCC: ",
        "ru": "🏆 ATNO! Новая территория DXCC: ",
        "cs": "🏆 ATNO! Nová země DXCC: ",
        "sk": "🏆 ATNO! Nová krajina DXCC: ",
        "uk": "🏆 ATNO! Нова територія DXCC: "
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_startup() {
    log("Award Tracker ready.");
    log("DXCC worked: " + dxcc_worked() + ", confirmed: " + dxcc_confirmed());
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    if atno {
        notify(atno_text() + call_sign);
        play_sound("new_dxcc");
    }
    log("DXCC: " + dxcc_worked() + " worked / " + dxcc_confirmed() + " confirmed");
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "dx-spot-alerts",
            "DX Spot Alerts (ATNO)",
            "Zapisuje spoty DX w logu wtyczek. Nie alarmuje.",
            "1.0.0",
            "SPLogbook",
            "DX",
            "📡",
            "dx_spot_alerts.rhai",
            r#"
// DX Spot Alerts: logs the cluster spots.
fn on_startup() {
    log("DX Spot Alerts ready.");
}

fn on_dx_spot(spotter, dx_call, freq_khz, band, comment, is_ft8) {
    log("Spot: " + dx_call + " @" + band);
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "propagation-watchdog",
            "Propagation Watchdog",
            "Powiadamia o otwarciach pasm.",
            "1.0.0",
            "SPLogbook",
            "DX",
            "☀",
            "propagation_watchdog.rhai",
            r#"
// Propagation Watchdog: notifies about band openings.
fn opening_text() {
    let texts = #{
        "pl": "📡 Otwarcie pasma: ",
        "en": "📡 Band opening: ",
        "de": "📡 Bandöffnung: ",
        "fr": "📡 Ouverture de bande : ",
        "es": "📡 Apertura de banda: ",
        "it": "📡 Apertura di banda: ",
        "ru": "📡 Открытие диапазона: ",
        "cs": "📡 Otevření pásma: ",
        "sk": "📡 Otvorenie pásma: ",
        "uk": "📡 Відкриття діапазону: "
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_startup() {
    log("Propagation Watchdog ready.");
}

fn on_band_opened(band) {
    notify(opening_text() + band);
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "band-activity-logger",
            "Band Activity Logger",
            "Zapisuje aktywność klastra z podziałem na pasma.",
            "1.0.0",
            "SPLogbook",
            "DX",
            "📊",
            "band_activity_logger.rhai",
            r#"
// Band Activity Logger: logs the cluster activity per band.
fn on_startup() {
    log("Band Activity Logger ready.");
}

fn on_dx_spot(spotter, dx_call, freq_khz, band, comment, is_ft8) {
    log(band + ": " + dx_call + " (" + spotter + ")");
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "qsl-reminder",
            "QSL Reminder",
            "Przypomina o wysyłce potwierdzeń QSL.",
            "1.0.0",
            "SPLogbook",
            "Awards",
            "📬",
            "qsl_reminder.rhai",
            r#"
// QSL Reminder: reminds about confirmations after each contact.
fn reminder_text() {
    let texts = #{
        "pl": "Pamiętaj o wysłaniu QSL do ",
        "en": "Remember to send a QSL to ",
        "de": "Denken Sie an die QSL-Karte für ",
        "fr": "N’oubliez pas d’envoyer une QSL à ",
        "es": "Recuerde enviar una QSL a ",
        "it": "Ricorda di inviare una QSL a ",
        "ru": "Не забудьте отправить QSL для ",
        "cs": "Nezapomeňte odeslat QSL pro ",
        "sk": "Nezabudnite odoslať QSL pre ",
        "uk": "Не забудьте надіслати QSL для "
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_startup() {
    log("QSL Reminder ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    notify(reminder_text() + call_sign);
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "voice-keyer-trigger",
            "Voice Keyer Trigger",
            "Po łączności pokazuje podziękowanie jako tekst na ekranie. Niczego nie odtwarza ani nie nadaje.",
            "1.0.0",
            "SPLogbook",
            "CW",
            "🎤",
            "voice_keyer_trigger.rhai",
            r#"
// Voice Keyer Trigger: announces a thank-you message after each QSO.
fn thanks_text() {
    let texts = #{
        "pl": "Dzięki za łączność, 73!",
        "en": "Thanks for the QSO, 73!",
        "de": "Danke für das QSO, 73!",
        "fr": "Merci pour le QSO, 73 !",
        "es": "¡Gracias por el QSO, 73!",
        "it": "Grazie per il QSO, 73!",
        "ru": "Спасибо за QSO, 73!",
        "cs": "Děkuji za spojení, 73!",
        "sk": "Ďakujem za spojenie, 73!",
        "uk": "Дякую за QSO, 73!"
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_startup() {
    log("Voice Keyer Trigger ready.");
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    send_voice(thanks_text());
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "ft8-wsjt-bridge",
            "FT8/WSJT-X Bridge",
            "Zapisuje w logu wtyczek zmiany częstotliwości, rodzaju emisji i połączenia z radiem.",
            "1.0.0",
            "SPLogbook",
            "Digital",
            "💻",
            "ft8_wsjt_bridge.rhai",
            r#"
// FT8/WSJT-X Bridge: monitors the radio state.
fn on_startup() {
    log("FT8/WSJT-X Bridge ready.");
}

fn on_rig_state(freq_mhz, mode, connected) {
    log("Rig: " + mode + " @ " + freq_mhz + " MHz, connected: " + connected);
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "wsjtx-new-dxcc",
            "WSJT-X New DXCC Alert",
            "Alerts once per station when a new DXCC entity calls CQ in WSJT-X or JTDX.",
            "1.0.0",
            "SPLogbook",
            "Digital",
            "📡",
            "wsjtx_new_dxcc.rhai",
            r#"
// WSJT-X New DXCC Alert: one notification per station when a new DXCC entity calls CQ.
fn text(key) {
    let texts = #{
        "pl": "Nowe DXCC w WSJT-X: ",
        "en": "New DXCC in WSJT-X: ",
        "de": "Neues DXCC in WSJT-X: ",
        "fr": "Nouveau DXCC dans WSJT-X : ",
        "es": "Nuevo DXCC en WSJT-X: ",
        "it": "Nuovo DXCC in WSJT-X: ",
        "ru": "Новый DXCC в WSJT-X: ",
        "cs": "Nové DXCC ve WSJT-X: ",
        "sk": "Nové DXCC vo WSJT-X: ",
        "uk": "Нове DXCC у WSJT-X: "
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_wsjtx_decode(call_sign, grid, snr, freq_hz, message, is_cq, mark) {
    if !is_cq || mark != "new_dxcc" || call_sign == "" {
        return;
    }
    let seen = memory_get("seen");
    if seen.contains("," + call_sign + ",") {
        return;
    }
    let list = if seen == "" { "," } else { seen };
    memory_set("seen", list + call_sign + ",");
    let info = dxcc_of(call_sign);
    let country = if "country" in info { " (" + info.country + ")" } else { "" };
    notify(text("new") + call_sign + country + ", " + snr + " dB");
    play_sound("alert");
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "qso-rate-goal",
            "QSO Rate and Daily Goal",
            "Shows the QSO rate of the current UTC hour every ten contacts and congratulates when the daily goal is reached.",
            "1.0.0",
            "SPLogbook",
            "Awards",
            "📈",
            "qso_rate_goal.rhai",
            r#"
// QSO Rate and Daily Goal. Change the number in daily_goal() to your own target.
fn daily_goal() { 100 }

fn text(key) {
    let rate = #{
        "pl": "QSO w tej godzinie UTC: ", "en": "QSOs this UTC hour: ",
        "de": "QSOs in dieser UTC-Stunde: ", "fr": "QSO dans cette heure UTC : ",
        "es": "QSO en esta hora UTC: ", "it": "QSO in quest’ora UTC: ",
        "ru": "QSO за этот час UTC: ",
        "cs": "QSO v této hodině UTC: ",
        "sk": "QSO v tejto hodine UTC: ",
        "uk": "QSO за цю годину UTC: "
    };
    let goal = #{
        "pl": "Cel dnia osiągnięty: ", "en": "Daily goal reached: ",
        "de": "Tagesziel erreicht: ", "fr": "Objectif du jour atteint : ",
        "es": "Objetivo del día alcanzado: ", "it": "Obiettivo del giorno raggiunto: ",
        "ru": "Цель дня достигнута: ",
        "cs": "Denní cíl splněn: ",
        "sk": "Denný cieľ splnený: ",
        "uk": "Мету дня досягнуто: "
    };
    let texts = if key == "rate" { rate } else { goal };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn bump(key) {
    let value = memory_get(key);
    let next = if value == "" { 1 } else { parse_int(value) + 1 };
    memory_set(key, next.to_string());
    next
}

fn on_qso_logged(call_sign, band, mode, freq, atno) {
    let day = utc_date();
    if memory_get("day") != day {
        memory_set("day", day);
        memory_set("today", "");
        memory_set("goal_done", "");
    }
    let hour = utc_hour().to_string();
    if memory_get("hour") != hour {
        memory_set("hour", hour);
        memory_set("this_hour", "");
    }
    let today = bump("today");
    let this_hour = bump("this_hour");
    if this_hour % 10 == 0 {
        notify(text("rate") + this_hour);
    }
    if today >= daily_goal() && memory_get("goal_done") == "" {
        memory_set("goal_done", "yes");
        notify(text("goal") + today + " QSO");
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "band-page-switcher",
            "Band Page Switcher",
            "Switches the workspace page when the radio changes band. Edit pages() in the script to match your page names.",
            "1.0.0",
            "SPLogbook",
            "DX",
            "📂",
            "band_page_switcher.rhai",
            r#"
// Band Page Switcher. Map bands to the names of your workspace pages.
fn pages() { #{ "6m": "VHF", "4m": "VHF", "2m": "VHF", "70cm": "VHF", "23cm": "VHF" } }
fn default_page() { "HF" }

fn on_rig_state(freq_mhz, mode, connected) {
    if !connected {
        return;
    }
    let band = band_of(freq_mhz);
    if band == "" || band == memory_get("band") {
        return;
    }
    memory_set("band", band);
    let map = pages();
    let page = if band in map { map[band] } else { default_page() };
    if page != memory_get("page") {
        memory_set("page", page);
        switch_page(page);
    }
}
"#,
        ),
        PluginCatalogEntry::bundled(
            "contest-rate",
            "Contest Rate Meter",
            "During a contest reports every 25 QSOs how many contacts were made in the current UTC hour.",
            "1.0.0",
            "SPLogbook",
            "Contest",
            "🏁",
            "contest_rate.rhai",
            r#"
// Contest Rate Meter: a short report every 25 contest QSOs.
fn every() { 25 }

fn text() {
    let texts = #{
        "pl": "Zawody: QSO w tej godzinie UTC: ", "en": "Contest: QSOs this UTC hour: ",
        "de": "Contest: QSOs in dieser UTC-Stunde: ", "fr": "Concours : QSO dans cette heure UTC : ",
        "es": "Concurso: QSO en esta hora UTC: ", "it": "Gara: QSO in quest’ora UTC: ",
        "ru": "Соревнования: QSO за этот час UTC: ",
        "cs": "Závod: QSO v této hodině UTC: ",
        "sk": "Preteky: QSO v tejto hodine UTC: ",
        "uk": "Змагання: QSO за цю годину UTC: "
    };
    let lang = language();
    if lang in texts { texts[lang] } else { texts["en"] }
}

fn on_contest_qso(call_sign, band, mode, sent, received, contest) {
    let hour = utc_hour().to_string();
    if memory_get("hour") != hour {
        memory_set("hour", hour);
        memory_set("this_hour", "0");
    }
    let total = parse_int(if memory_get("total") == "" { "0" } else { memory_get("total") }) + 1;
    memory_set("total", total.to_string());
    let this_hour = parse_int(memory_get("this_hour")) + 1;
    memory_set("this_hour", this_hour.to_string());
    if total % every() == 0 {
        notify(text() + this_hour + " (" + contest + ", " + total + ")");
    }
}
"#,
        ),
    ]
}

/// Błędy operacji na repozytorium wtyczek (Marketplace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceError {
    ParseCatalog(String),
    FetchCatalog(String),
    HttpStatus(u16),
    ReadResponseBody(String),
    InvalidFilename(String),
    DisallowedPath(String),
    MissingDownloadUrl,
    MissingSha256,
    Sha256Mismatch,
    CreateDirectory(String),
    WriteScript { path: String, detail: String },
    SerializeManifest(String),
    WriteManifest { path: String, detail: String },
    RemoveScript { path: String, detail: String },
}

impl std::fmt::Display for MarketplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ParseCatalog(e) => write!(f, "Failed to parse catalog: {e}"),
            Self::FetchCatalog(e) => write!(f, "Failed to fetch catalog: {e}"),
            Self::HttpStatus(status) => write!(f, "Catalog server returned status {status}"),
            Self::ReadResponseBody(e) => write!(f, "Failed to read response body: {e}"),
            Self::InvalidFilename(name) => write!(f, "Invalid plugin filename: {name}"),
            Self::DisallowedPath(path) => write!(f, "Disallowed plugin path: {path}"),
            Self::MissingDownloadUrl => write!(f, "Missing download URL for plugin"),
            Self::MissingSha256 => {
                write!(f, "Plugin has no SHA256 checksum - installation refused")
            }
            Self::Sha256Mismatch => write!(f, "Plugin SHA256 checksum mismatch"),
            Self::CreateDirectory(e) => write!(f, "Failed to create plugins directory: {e}"),
            Self::WriteScript { path, detail } => {
                write!(f, "Failed to write script {path}: {detail}")
            }
            Self::SerializeManifest(e) => write!(f, "Failed to serialize manifest: {e}"),
            Self::WriteManifest { path, detail } => {
                write!(f, "Failed to write manifest {path}: {detail}")
            }
            Self::RemoveScript { path, detail } => {
                write!(f, "Failed to remove script {path}: {detail}")
            }
        }
    }
}

impl std::error::Error for MarketplaceError {}

/// Parsuje katalog ze zdalnego JSON (format zgodny z [`PluginCatalogEntry`]).
pub fn parse_catalog(json: &str) -> Result<Vec<PluginCatalogEntry>, MarketplaceError> {
    serde_json::from_str::<Vec<PluginCatalogEntry>>(json)
        .map_err(|e| MarketplaceError::ParseCatalog(e.to_string()))
}

/// Pobiera i parsuje zdalny katalog. Błąd trafia do okna, które pokazuje wtedy
/// [`bundled_catalog`] i mówi, dlaczego (`D-08-MED-04`).
pub async fn fetch_catalog() -> Result<Vec<PluginCatalogEntry>, MarketplaceError> {
    let catalog_url = validate_download_url(REMOTE_CATALOG_URL)?;
    let client = crate::core::http::http_client_no_redirect(15);
    let resp = client
        .get(catalog_url)
        .header("User-Agent", crate::core::http::USER_AGENT)
        .send()
        .await
        .map_err(|e| MarketplaceError::FetchCatalog(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(MarketplaceError::HttpStatus(resp.status().as_u16()));
    }

    let body = crate::core::http::read_text_capped(resp, MAX_CATALOG_BYTES)
        .await
        .map_err(|e| MarketplaceError::ReadResponseBody(e.to_string()))?;
    let entries = parse_catalog(&body)?;
    if entries.is_empty() {
        return Err(MarketplaceError::ParseCatalog("empty catalog".to_string()));
    }
    Ok(entries)
}

/// Waliduje nazwę pliku/identyfikator pod kątem prób wyjścia poza katalog (`Path Traversal`).
fn validate_safe_filename(name: &str) -> Result<(), MarketplaceError> {
    if name.trim().is_empty()
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
    {
        return Err(MarketplaceError::InvalidFilename(name.to_string()));
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err(MarketplaceError::DisallowedPath(name.to_string())),
    }
}

/// Nazwa pliku skryptu wtyczki: bezpieczna nazwa z rozszerzeniem `.rhai` (M-05). Bez tego
/// wpis katalogu mógł zapisać lub usunąć dowolny plik w katalogu wtyczek (np. `evil.exe`
/// albo manifest `<id>.json` innej wtyczki).
fn validate_script_filename(name: &str) -> Result<(), MarketplaceError> {
    validate_safe_filename(name)?;
    let is_rhai = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rhai"));
    if is_rhai {
        Ok(())
    } else {
        Err(MarketplaceError::InvalidFilename(name.to_string()))
    }
}

/// Ścieżka bocznego manifestu instalacji dla wtyczki.
fn manifest_path(plugins_dir: &Path, id: &str) -> PathBuf {
    plugins_dir.join(format!("{id}.json"))
}

/// Ścieżka docelowego skryptu `.rhai` dla wtyczki.
fn script_path(plugins_dir: &Path, entry: &PluginCatalogEntry) -> PathBuf {
    plugins_dir.join(&entry.file)
}

/// Manifest boczny (wersja + suma kontrolna + data instalacji).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledManifest {
    pub id: String,
    pub version: String,
    pub sha256: Option<String>,
    /// Plik skryptu. Manifesty sprzed `v1.6.0` go nie mają.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

fn read_manifest(plugins_dir: &Path, id: &str) -> Option<InstalledManifest> {
    validate_safe_filename(id).ok()?;
    let raw = std::fs::read_to_string(manifest_path(plugins_dir, id)).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Odczytuje wersję zainstalowanej wtyczki (lub `None`).
pub fn read_installed_version(plugins_dir: &Path, id: &str) -> Option<String> {
    read_manifest(plugins_dir, id).map(|m| m.version)
}

/// Skrypt zainstalowanej wtyczki: z nazwy w manifeście, a w starszym manifeście po sumie.
fn installed_script(plugins_dir: &Path, id: &str) -> Option<PathBuf> {
    let manifest = read_manifest(plugins_dir, id)?;
    if let Some(file) = manifest.file {
        validate_script_filename(&file).ok()?;
        return Some(plugins_dir.join(file)).filter(|path| path.is_file());
    }
    let sha256 = manifest.sha256?;
    let entries = std::fs::read_dir(plugins_dir).ok()?;
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| validate_script_filename(name).is_ok())
            && super::read_script_capped(path)
                .is_ok_and(|text| crate::cloud::updater::verify_sha256(text.as_bytes(), &sha256))
    })
}

fn remove_script(script: &Path) -> Result<(), MarketplaceError> {
    std::fs::remove_file(script).map_err(|e| MarketplaceError::RemoveScript {
        path: script.display().to_string(),
        detail: e.to_string(),
    })
}

/// Czy `offered` jest nowsze od `installed`. Wersja, której nie da się porównać, nie jest
/// aktualizacją.
fn is_newer(offered: &str, installed: &str) -> bool {
    let parse = |text: &str| semver::Version::parse(text.trim().trim_start_matches('v'));
    matches!((parse(offered), parse(installed)), (Ok(offered), Ok(installed)) if offered > installed)
}

/// Określa stan instalacji wtyczki względem katalogu.
pub fn install_status(plugins_dir: &Path, entry: &PluginCatalogEntry) -> InstallStatus {
    match read_installed_version(plugins_dir, &entry.id) {
        None => InstallStatus::NotInstalled,
        Some(current) if is_newer(&entry.version, &current) => InstallStatus::UpdateAvailable {
            installed: current,
            latest: entry.version.clone(),
        },
        Some(current) => InstallStatus::Installed { version: current },
    }
}

/// Pobiera (lub bierze wbudowane) źródło wtyczki i weryfikuje SHA256.
async fn obtain_source(entry: &PluginCatalogEntry) -> Result<Vec<u8>, MarketplaceError> {
    if let Some(source) = &entry.source {
        return Ok(source.as_bytes().to_vec());
    }

    let mut current_url = validate_download_url(&entry.download_url)?;
    let client = crate::core::http::http_client_no_redirect(60);
    let resp = {
        let mut hops = 0u8;
        loop {
            let r = client
                .get(current_url.clone())
                .header("User-Agent", crate::core::http::USER_AGENT)
                .send()
                .await
                .map_err(|e| MarketplaceError::FetchCatalog(e.to_string()))?;
            if r.status().is_redirection() && hops < 3 {
                let loc = r
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        MarketplaceError::DisallowedPath(
                            "brak nagłówka Location w przekierowaniu".into(),
                        )
                    })?;
                let next = current_url.join(loc).map_err(|_| {
                    MarketplaceError::DisallowedPath(format!(
                        "nieprawidłowy cel przekierowania: {loc}"
                    ))
                })?;
                current_url = validate_redirect_url(next.as_str())?;
                hops += 1;
                continue;
            }
            break r;
        }
    };

    if !resp.status().is_success() {
        return Err(MarketplaceError::HttpStatus(resp.status().as_u16()));
    }

    let script_limit = usize::try_from(crate::plugins::MAX_SCRIPT_BYTES).unwrap_or(usize::MAX);
    let bytes = crate::core::http::read_response_capped(resp, script_limit)
        .await
        .map_err(|e| MarketplaceError::ReadResponseBody(e.to_string()))?;

    // Zdalna zawartość musi mieć obowiązkową sumę kontrolną — bez niej nie
    // instalujemy, aby nie dopuścić do wykonania niezweryfikowanego kodu.
    let expected = entry
        .sha256
        .as_deref()
        .ok_or(MarketplaceError::MissingSha256)?;
    if !crate::cloud::updater::verify_sha256(&bytes, expected) {
        return Err(MarketplaceError::Sha256Mismatch);
    }

    Ok(bytes)
}

/// Instaluje wtyczkę do katalogu pluginów. Zwraca ścieżkę zapisanego skryptu.
pub async fn install_entry(
    entry: &PluginCatalogEntry,
    plugins_dir: &Path,
) -> Result<PathBuf, MarketplaceError> {
    validate_safe_filename(&entry.id)?;
    validate_script_filename(&entry.file)?;

    let bytes = obtain_source(entry).await?;

    let sha256 = crate::cloud::updater::sha256_hex(&bytes);
    // Obowiązkowa weryfikacja sumy kontrolnej — wtyczki bez skrótu nie są instalowane.
    let expected = entry
        .sha256
        .as_deref()
        .ok_or(MarketplaceError::MissingSha256)?;
    if !crate::cloud::updater::verify_sha256(&bytes, expected) {
        return Err(MarketplaceError::Sha256Mismatch);
    }

    if let Some(parent) = plugins_dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::create_dir_all(plugins_dir)
        .map_err(|e| MarketplaceError::CreateDirectory(e.to_string()))?;

    let script = script_path(plugins_dir, entry);
    std::fs::write(&script, &bytes).map_err(|e| MarketplaceError::WriteScript {
        path: script.display().to_string(),
        detail: e.to_string(),
    })?;

    // Poprzednia wersja pod inną nazwą działałaby dalej obok nowej (`D-08-MED-03`).
    if let Some(old) = installed_script(plugins_dir, &entry.id)
        && old.canonicalize().ok() != script.canonicalize().ok()
    {
        remove_script(&old)?;
    }

    let manifest = InstalledManifest {
        id: entry.id.clone(),
        version: entry.version.clone(),
        sha256: Some(sha256),
        file: Some(entry.file.clone()),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| MarketplaceError::SerializeManifest(e.to_string()))?;
    let m_path = manifest_path(plugins_dir, &entry.id);
    std::fs::write(&m_path, manifest_json).map_err(|e| MarketplaceError::WriteManifest {
        path: m_path.display().to_string(),
        detail: e.to_string(),
    })?;

    Ok(script)
}

/// Odinstalowuje wtyczkę (usuwa skrypt i manifest boczny).
pub fn uninstall_entry(
    plugins_dir: &Path,
    entry: &PluginCatalogEntry,
) -> Result<(), MarketplaceError> {
    validate_safe_filename(&entry.id)?;
    validate_script_filename(&entry.file)?;

    if let Some(old) = installed_script(plugins_dir, &entry.id) {
        remove_script(&old)?;
    }
    let script = script_path(plugins_dir, entry);
    if script.exists() {
        remove_script(&script)?;
    }
    let manifest = manifest_path(plugins_dir, &entry.id);
    if manifest.exists() {
        let _ = std::fs::remove_file(&manifest);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "splogbook_marketplace_{}_{}_{}",
            name,
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn bundled_catalog_contains_named_plugins() {
        let catalog = bundled_catalog();
        let ids: Vec<&str> = catalog.iter().map(|e| e.id.as_str()).collect();
        for expected in [
            "pota-helper",
            "sota-helper",
            "cw-macros",
            "contest-assistant",
            "rotor-assistant",
            "award-tracker",
        ] {
            assert!(ids.contains(&expected), "brak wtyczki {expected}");
        }
        // Każdy wpis wbudowany ma źródło i zgodną sumę kontrolną.
        for e in &catalog {
            let src = e.source.as_deref().expect("wbudowane źródło");
            assert!(crate::cloud::updater::verify_sha256(
                src.as_bytes(),
                e.sha256.as_deref().unwrap()
            ));
        }
    }

    /// Wczytuje wtyczkę z katalogu wbudowanego do silnika w podanym języku interfejsu.
    fn load_bundled(id: &str, lang: &str) -> crate::plugins::PluginEngine {
        let catalog = bundled_catalog();
        let entry = catalog
            .iter()
            .find(|e| e.id == id)
            .expect("wtyczka w katalogu");
        let engine = crate::plugins::PluginEngine::new();
        let dir = std::env::temp_dir().join(format!("splog_lang_{}_{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(&entry.file);
        std::fs::write(&path, entry.source.as_deref().unwrap()).unwrap();
        let mut engine = engine;
        engine.load_script(id, &path);
        assert!(
            engine.infos()[0].loaded,
            "{id}: {:?}",
            engine.infos()[0].error
        );
        engine.set_language(lang);
        std::fs::remove_dir_all(&dir).unwrap();
        engine
    }

    /// Każdy napis wtyczki ma tłumaczenie na każdy język programu.
    #[test]
    fn v160_6_bundled_plugin_texts_have_every_language() {
        let mut texts = 0;
        for entry in bundled_catalog() {
            let source = entry.source.as_deref().unwrap();
            for map in source.split("#{").skip(1).filter(|m| m.contains("\"pl\":")) {
                let map = map.split('}').next().unwrap();
                texts += 1;
                for lang in crate::core::i18n::Language::ALL {
                    let name = format!("\"{}\": \"", lang.code());
                    assert_eq!(map.matches(&name).count(), 1, "{} {name} {map}", entry.id);
                }
            }
        }
        assert_eq!(texts, 8);
    }

    #[test]
    fn bundled_plugins_speak_the_interface_language() {
        // Polski tekst w skryptach wbudowanych występuje tylko jako tłumaczenie "pl".
        for entry in bundled_catalog() {
            for line in entry.source.as_deref().unwrap().lines() {
                let polish = line.chars().any(|c| "ąćęłńóśźżĄĆĘŁŃÓŚŹŻ".contains(c));
                assert!(
                    !polish || line.contains("\"pl\":"),
                    "{}: tekst tylko po polsku: {line}",
                    entry.id
                );
            }
        }

        let qso = crate::plugins::QsoHookContext {
            callsign: "DL1ABC".into(),
            band: "20m".into(),
            mode: "SSB".into(),
            freq_mhz: 14.2,
            is_atno: true,
        };
        let engine = load_bundled("qsl-reminder", "de");
        engine.run_on_qso_logged(&qso);
        assert_eq!(
            engine.drain_notifications(),
            ["Denken Sie an die QSL-Karte für DL1ABC"]
        );

        let engine = load_bundled("award-tracker", "en");
        engine.run_on_qso_logged(&qso);
        assert_eq!(
            engine.drain_notifications(),
            ["🏆 ATNO! New DXCC entity: DL1ABC"]
        );

        let engine = load_bundled("propagation-watchdog", "fr");
        engine.run_on_band_opened("15m");
        assert_eq!(
            engine.drain_notifications(),
            ["📡 Ouverture de bande : 15m"]
        );

        let engine = load_bundled("voice-keyer-trigger", "it");
        engine.run_on_qso_logged(&qso);
        assert!(engine.drain_commands().iter().any(|c| matches!(
            c,
            crate::plugins::bridge::PluginCommand::SendVoice { text } if text == "Grazie per il QSO, 73!"
        )));
    }

    #[test]
    fn new_bundled_plugins_run_on_their_hooks() {
        use crate::plugins::{ContestQsoHookContext, DecodeHookContext, PluginEngine};
        let catalog = bundled_catalog();
        let engine_for = |id: &str| {
            let entry = catalog
                .iter()
                .find(|e| e.id == id)
                .expect("wtyczka w katalogu");
            let mut engine = PluginEngine::new();
            engine
                .eval(entry.source.as_deref().unwrap())
                .expect("skrypt się kompiluje");
            let dir =
                std::env::temp_dir().join(format!("splog_bundled_{}_{id}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(&entry.file);
            std::fs::write(&path, entry.source.as_deref().unwrap()).unwrap();
            engine.load_script(id, &path);
            assert!(
                engine.infos()[0].loaded,
                "{id}: {:?}",
                engine.infos()[0].error
            );
            engine.set_language("en");
            std::fs::remove_dir_all(&dir).unwrap();
            engine
        };

        // Alarm nowego DXCC: tylko CQ z oznaczeniem new_dxcc, raz na stację.
        let engine = engine_for("wsjtx-new-dxcc");
        let decode = |call: &str, mark: &str, is_cq: bool| DecodeHookContext {
            callsign: call.into(),
            grid: "KP03".into(),
            snr: -15,
            freq_hz: 14_075_000,
            message: format!("CQ {call} KP03"),
            is_cq,
            mark: mark.into(),
        };
        engine.run_on_wsjtx_decode(&decode("3Y0J", "new_dxcc", true));
        engine.run_on_wsjtx_decode(&decode("3Y0J", "new_dxcc", true));
        engine.run_on_wsjtx_decode(&decode("K1ABC", "worked", true));
        engine.run_on_wsjtx_decode(&decode("VP8A", "new_dxcc", false));
        let notes = engine.drain_notifications();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("New DXCC in WSJT-X: 3Y0J"),
            "{notes:?}"
        );
        assert!(engine.drain_commands().iter().any(|c| matches!(
            c,
            crate::plugins::bridge::PluginCommand::PlaySound { name } if name == "alert"
        )));
        assert_eq!(engine.drain_log(), [] as [String; 0], "bez błędów skryptu");

        // Tempo QSO: raport co dziesiątą łączność w godzinie.
        let engine = engine_for("qso-rate-goal");
        for i in 0..10 {
            engine.run_on_qso_logged(&crate::plugins::QsoHookContext {
                callsign: format!("SP{i}ABC"),
                band: "20m".into(),
                mode: "CW".into(),
                freq_mhz: 14.025,
                is_atno: false,
            });
        }
        let notes = engine.drain_notifications();
        assert_eq!(notes, ["QSOs this UTC hour: 10"]);
        assert_eq!(engine.drain_log(), [] as [String; 0]);

        // Przełącznik stron: zmiana pasma przełącza stronę tylko raz.
        let engine = engine_for("band-page-switcher");
        engine.run_on_rig_state(144.300, "USB", true);
        engine.run_on_rig_state(144.310, "USB", true);
        engine.run_on_rig_state(14.074, "USB", true);
        engine.run_on_rig_state(7.074, "USB", true);
        engine.run_on_rig_state(3.573, "USB", false);
        let pages: Vec<String> = engine
            .drain_commands()
            .into_iter()
            .filter_map(|c| match c {
                crate::plugins::bridge::PluginCommand::SwitchPage { name } => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(pages, ["VHF", "HF"]);
        assert_eq!(engine.drain_log(), [] as [String; 0]);

        // Tempo zawodów: raport co 25 łączności.
        let engine = engine_for("contest-rate");
        for i in 0..25 {
            engine.run_on_contest_qso(&ContestQsoHookContext {
                callsign: format!("DL{i}AA"),
                band: "40m".into(),
                mode: "CW".into(),
                sent: format!("{:03}", i + 1),
                received: "001".into(),
                contest: "SP-DX".into(),
            });
        }
        assert_eq!(
            engine.drain_notifications(),
            ["Contest: QSOs this UTC hour: 25 (SP-DX, 25)"]
        );
        assert_eq!(engine.drain_log(), [] as [String; 0]);
    }

    #[test]
    fn parse_catalog_accepts_json() {
        let json = r#"[{
            "id": "test-plugin",
            "name": "Test",
            "description": "desc",
            "version": "1.0.0",
            "author": "A",
            "category": "DX",
            "icon": "📡",
            "file": "test.rhai",
            "download_url": "https://example.com/test.rhai",
            "sha256": "abc"
        }]"#;
        let parsed = parse_catalog(json).expect("parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "test-plugin");
        assert_eq!(parsed[0].sha256.as_deref(), Some("abc"));
        assert!(parsed[0].source.is_none());
    }

    #[tokio::test]
    async fn install_and_uninstall_bundled_entry() {
        let dir = temp_dir("install");
        let entry = bundled_catalog()
            .into_iter()
            .find(|e| e.id == "pota-helper")
            .unwrap();
        let path = install_entry(&entry, &dir).await.expect("install");
        assert!(path.exists());
        assert_eq!(
            install_status(&dir, &entry),
            InstallStatus::Installed {
                version: "1.0.0".into()
            }
        );

        uninstall_entry(&dir, &entry).expect("uninstall");
        assert!(!path.exists());
        assert_eq!(install_status(&dir, &entry), InstallStatus::NotInstalled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn install_refuses_entry_without_checksum() {
        let dir = temp_dir("no_checksum");
        let entry = PluginCatalogEntry {
            id: "no-sum".to_string(),
            name: "No checksum".to_string(),
            description: String::new(),
            version: "1.0.0".to_string(),
            author: String::new(),
            category: "DX".to_string(),
            icon: String::new(),
            file: "no_sum.rhai".to_string(),
            download_url: String::new(),
            sha256: None,
            min_version: None,
            source: Some("// brak sumy kontrolnej".to_string()),
        };
        let res = install_entry(&entry, &dir).await;
        assert!(
            res.is_err(),
            "instalacja bez sumy kontrolnej musi zostać odrzucona"
        );
        assert!(matches!(res.unwrap_err(), MarketplaceError::MissingSha256));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_status_detects_update() {
        let dir = temp_dir("status");
        std::fs::create_dir_all(&dir).unwrap();
        let mut entry = bundled_catalog()
            .into_iter()
            .find(|e| e.id == "cw-macros")
            .unwrap();
        entry.version = "9.9.9".to_string();

        // Ręcznie zapisz manifest starszej wersji.
        let manifest = InstalledManifest {
            id: entry.id.clone(),
            version: "1.0.0".to_string(),
            sha256: None,
            file: None,
        };
        std::fs::write(
            manifest_path(&dir, &entry.id),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();

        assert_eq!(
            install_status(&dir, &entry),
            InstallStatus::UpdateAvailable {
                installed: "1.0.0".into(),
                latest: "9.9.9".into()
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `D-08-MED-04`: starsza wersja z katalogu wbudowanego nie jest „aktualizacją”.
    #[test]
    fn v160_7b_an_older_version_is_not_an_update() {
        for (offered, installed, update) in [
            ("1.1.0", "1.0.0", true),
            ("1.10.0", "1.9.0", true),
            ("1.0.0", "1.1.0", false),
            ("1.0.0", "1.0.0", false),
            ("new", "1.0.0", false),
        ] {
            assert_eq!(
                is_newer(offered, installed),
                update,
                "{installed} -> {offered}"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let entry = bundled_catalog().remove(0);
        let manifest = format!(r#"{{"id":"{}","version":"1.1.0","sha256":null}}"#, entry.id);
        std::fs::write(manifest_path(dir.path(), &entry.id), manifest).unwrap();
        assert_eq!(
            install_status(dir.path(), &entry),
            InstallStatus::Installed {
                version: "1.1.0".into()
            }
        );
    }

    fn scripts_in(dir: &Path) -> Vec<String> {
        let mut engine = crate::plugins::PluginEngine::new();
        engine.load_dir(dir);
        engine
            .infos()
            .iter()
            .map(|info| info.name.clone())
            .collect()
    }

    /// `D-08-MED-03`: nowa nazwa pliku nie zostawia starej wtyczki działającej obok nowej,
    /// także po instalacji ze starszej wersji programu (manifest bez nazwy pliku).
    #[tokio::test]
    async fn v160_7b_a_renamed_plugin_leaves_no_old_script() {
        for old_manifest in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            std::fs::write(dir.join("mine.rhai"), "fn on_startup() { }").unwrap();
            let first = s17g_entry("first.rhai");
            install_entry(&first, dir).await.unwrap();
            if old_manifest {
                let path = manifest_path(dir, &first.id);
                let mut manifest: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                assert!(manifest.as_object_mut().unwrap().remove("file").is_some());
                std::fs::write(&path, manifest.to_string()).unwrap();
            }
            let mut second = s17g_entry("second.rhai");
            second.version = "2.0.0".to_string();
            second.source = Some("// second".to_string());
            second.sha256 = Some(crate::cloud::updater::sha256_hex(b"// second"));
            install_entry(&second, dir).await.unwrap();
            assert_eq!(scripts_in(dir), ["mine", "second"], "{old_manifest}");

            // Katalog cofnął nazwę: odinstalowanie usuwa to, co naprawdę zainstalowano.
            uninstall_entry(dir, &first).unwrap();
            assert_eq!(scripts_in(dir), ["mine"], "{old_manifest}");
        }
    }

    /// Nazwa pliku z manifestu nie wyprowadza usuwania poza katalog wtyczek.
    #[test]
    fn v160_7b_a_manifest_cannot_point_outside_the_plugins() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins");
        std::fs::create_dir(&dir).unwrap();
        let outside = root.path().join("outside.rhai");
        std::fs::write(&outside, "// keep").unwrap();
        let entry = s17g_entry("inside.rhai");
        let manifest = format!(
            r#"{{"id":"{}","version":"1.0.0","sha256":null,"file":"../outside.rhai"}}"#,
            entry.id
        );
        std::fs::write(manifest_path(&dir, &entry.id), manifest).unwrap();
        uninstall_entry(&dir, &entry).unwrap();
        assert!(outside.exists());
    }

    /// `G-08-LOW-01`: zainstalowany skrypt `.RHAI` jest też wczytywany.
    #[tokio::test]
    async fn v160_7b_an_upper_case_extension_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        install_entry(&s17g_entry("good.RHAI"), dir.path())
            .await
            .unwrap();
        assert_eq!(scripts_in(dir.path()), ["good"]);
    }

    /// STAGE-V140-S17G (M-05): wpis katalogu musi wskazywać skrypt `.rhai`.
    fn s17g_entry(file: &str) -> PluginCatalogEntry {
        let source = "// s17g".to_string();
        PluginCatalogEntry {
            id: "s17g-evil".to_string(),
            name: "Evil".to_string(),
            description: String::new(),
            version: "1.0.0".to_string(),
            author: String::new(),
            category: "DX".to_string(),
            icon: String::new(),
            file: file.to_string(),
            download_url: String::new(),
            sha256: Some(crate::cloud::updater::sha256_hex(source.as_bytes())),
            min_version: None,
            source: Some(source),
        }
    }

    #[tokio::test]
    async fn s17g_m05_install_refuses_a_script_without_the_rhai_extension() {
        for file in ["evil.exe", "evil", "evil.rhai.json", "s17g-evil.json"] {
            let dir = temp_dir("s17g_install");
            let res = install_entry(&s17g_entry(file), &dir).await;
            assert!(
                matches!(res, Err(MarketplaceError::InvalidFilename(_))),
                "{file}: {res:?}"
            );
            assert!(!dir.join(file).exists(), "{file} not written");
            let _ = std::fs::remove_dir_all(&dir);
        }

        let dir = temp_dir("s17g_install_ok");
        let res = install_entry(&s17g_entry("good.RHAI"), &dir).await;
        assert!(res.is_ok(), "{res:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s17g_m05_uninstall_does_not_delete_a_file_that_is_not_a_script() {
        let dir = temp_dir("s17g_uninstall");
        std::fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("station_config.json");
        std::fs::write(&keep, b"{}").unwrap();
        let res = uninstall_entry(&dir, &s17g_entry("station_config.json"));
        assert!(
            matches!(res, Err(MarketplaceError::InvalidFilename(_))),
            "{res:?}"
        );
        assert!(keep.exists(), "a non-script file is left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `10B.1h` (`F-HIGH-16`): katalog może wskazać tylko oficjalne repozytorium; hosty plików
    /// wydań GitHub są dozwolone wyłącznie po przekierowaniu.
    #[test]
    fn f_high_16_download_urls_stay_in_the_official_repository() {
        for good in [
            "https://github.com/sp6ina/SPLogbook/releases/download/v1.4.0/p.rhai",
            "https://raw.githubusercontent.com/sp6ina/SPLogbook/main/plugins/p.rhai",
            "https://splogbook.org/plugins/p.rhai",
        ] {
            assert!(validate_download_url(good).is_ok(), "{good}");
            assert!(validate_redirect_url(good).is_ok(), "{good}");
        }
        for bad in [
            "https://github.com/attacker/SPLogbook/releases/download/v1/p.rhai",
            "https://raw.githubusercontent.com/attacker/repo/main/p.rhai",
            "https://github.com/sp6ina/SPLogbookX/raw/main/p.rhai",
            "https://github.com/sp6ina/splogbook-fork/p.rhai",
            "https://splogbook.org/other/p.rhai",
            "https://objects.githubusercontent.com/some/asset.rhai",
        ] {
            assert!(validate_download_url(bad).is_err(), "{bad}");
        }
        assert!(
            validate_redirect_url("https://objects.githubusercontent.com/x/asset.rhai").is_ok()
        );
        assert!(
            validate_redirect_url("https://release-assets.githubusercontent.com/x/a.rhai").is_ok()
        );
        assert!(validate_redirect_url("https://github.com/attacker/p.rhai").is_err());
        assert!(validate_redirect_url("https://evil.example.com/p.rhai").is_err());
    }
}
