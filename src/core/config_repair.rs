// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Plik ustawień z jedną złą wartością: ta wartość wraca do domyślnej, reszta zostaje
//! (`G-10-MED-01`). Radio z nieczytelnym sposobem połączenia nie dostaje zgadywanych ustawień,
//! tylko wypada z listy.

use super::cat_config::{
    CURRENT_SCHEMA_VERSION, CatStationConfig, HamlibBackendConfig, RigBackendConfig, RigConfig,
    default_command_timeout_ms, default_poll_interval_ms,
};
use super::rig_id::RigId;
use super::station::{AppConfig, StationProfile};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Część ustawień radia, której wartości nie zastępują pojedyncze wartości domyślne.
const RADIO_CONNECTION: &str = ".backend";

/// Wskazanie wpisu w pęku kluczy. Bez niego program nie zna haseł, a pierwszy zapis ustawień
/// zgubiłby je na dobre, więc o dalszej pracy decyduje operator.
pub(super) const SECRETS_LINK: &str = "secret_store_id";

/// Wyłączniki funkcji, które same łączą się z siecią albo uruchamiają cudzy kod, a domyślnie są
/// włączone. Nieczytelna wartość mogła znaczyć „wyłączone” (`RD-3-LOW-03`).
const SWITCHES: [&str; 4] = [
    "plugins_enabled",
    "qrz_auto_lookup",
    "callbook_cache_enabled",
    "wsjtx.enabled",
];

/// Bezpieczny zamiennik nieczytelnej wartości: domyślna z wyłączonymi [`SWITCHES`]. `None`: program
/// i tak użyje zwykłej wartości domyślnej.
fn switched_off(path: &str, default: Option<&Value>) -> Option<Value> {
    if SWITCHES.contains(&path) {
        return Some(Value::Bool(false));
    }
    let inside = |switch: &&str| -> Option<String> {
        Some(switch.strip_prefix(path)?.strip_prefix('.')?.to_string())
    };
    let names: Vec<String> = SWITCHES.iter().filter_map(inside).collect();
    let mut fields = default.filter(|_| !names.is_empty())?.as_object()?.clone();
    for name in names {
        fields.insert(name, Value::Bool(false));
    }
    Some(Value::Object(fields))
}

/// Wzór pozycji, której pola są wymagane, a domyślne ustawienia jej nie mają.
fn template(path: &str) -> Option<Value> {
    let path = inside_station(path);
    let item =
        |list: &str| -> Option<usize> { path.strip_prefix(list)?.strip_prefix(" #")?.parse().ok() };
    let value = if path == "cat_station" {
        serde_json::to_value(CatStationConfig::default())
    } else if let Some(number) = item("station_profiles") {
        serde_json::to_value(StationProfile {
            id: format!("restored-{number}"),
            ..StationProfile::default()
        })
    } else if item("cat_station.rigs").is_some() {
        serde_json::to_value(RigConfig {
            id: RigId::hub(),
            enabled: true,
            display_name: String::new(),
            poll_interval_ms: default_poll_interval_ms(),
            command_timeout_ms: default_command_timeout_ms(),
            backend: RigBackendConfig::Hamlib(HamlibBackendConfig::default()),
        })
    } else {
        return None;
    };
    value.ok()
}

/// Ustawienia radiów są też w zestawach, pod dłuższą ścieżką.
fn inside_station(path: &str) -> &str {
    path.rfind("cat_station").map_or(path, |at| &path[at..])
}

/// Pola, bez których radio traci sens: połączenie i to, czym różni się od innych.
fn required(path: &str) -> bool {
    path.ends_with(RADIO_CONNECTION)
        || inside_station(path).starts_with("cat_station.rigs #")
            && path.rsplit('.').next() == Some("id")
}

/// Co stało się z plikiem ustawień przy wczytywaniu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsRepair {
    /// Miejsca w pliku, które wróciły do wartości domyślnych.
    pub lost: Vec<String>,
    /// Kopia pliku sprzed naprawy; `None`, gdy nie dało się jej zapisać.
    pub copy: Option<PathBuf>,
}

/// Ustawienia z pliku i miejsca, które wróciły do wartości domyślnych.
///
/// # Errors
/// Plik nie jest obiektem JSON.
pub fn read(data: &str) -> Result<(AppConfig, Vec<String>), serde_json::Error> {
    let error = match serde_json::from_str(data) {
        Ok(config) => return Ok((config, Vec::new())),
        Err(e) => e,
    };
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(data) else {
        return Err(error);
    };
    let defaults = serde_json::to_value(AppConfig::default()).unwrap_or_default();
    let mut mender = Mender::default();
    let mut kept = Map::new();
    for (name, value) in fields {
        let fits = |value: &Value| {
            let one = Map::from_iter([(name.clone(), value.clone())]);
            serde_json::from_value::<AppConfig>(Value::Object(one)).is_ok()
        };
        if let Some(value) = mender.mend(&value, &name, defaults.get(&name), &fits) {
            kept.insert(name, value);
            continue;
        }
        if let Some(value) = switched_off(&name, defaults.get(&name)).filter(|value| fits(value)) {
            kept.insert(name.clone(), value);
        }
        mender.lost.push(name);
    }
    let config = serde_json::from_value(Value::Object(kept)).map_err(|_| error)?;
    Ok((config, mender.lost))
}

type Fits<'a> = dyn Fn(&Value) -> bool + 'a;

#[derive(Default)]
struct Mender {
    lost: Vec<String>,
}

impl Mender {
    /// Najbliższa `value` wartość, którą program odczyta; `None`, gdy żadna jej część nie
    /// ocalała. `fits` sprawdza wartość na jej miejscu w ustawieniach.
    fn mend(
        &mut self,
        value: &Value,
        path: &str,
        default: Option<&Value>,
        fits: &Fits<'_>,
    ) -> Option<Value> {
        if fits(value) {
            return Some(value.clone());
        }
        if required(path) {
            return None;
        }
        let pattern = template(path);
        let default = pattern.as_ref().or(default);
        match value {
            Value::Array(items) => self.mend_list(items, path, fits),
            Value::Object(fields) if fits(&Value::Object(Map::new())) => {
                self.mend_fields(fields, Map::new(), path, default, fits)
            }
            // Pola wymagane: brakujące i nieczytelne biorą się z domyślnego obiektu.
            Value::Object(fields) if default.is_some_and(|d| d.is_object() && fits(d)) => {
                let known = self.lost.len();
                let base = default
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let mended = self.mend_fields(fields, base, path, default, fits)?;
                if self.lost.len() == known {
                    self.lost.push(path.to_string());
                }
                Some(mended)
            }
            Value::Object(fields) => self.mend_one_field(fields, path, default, fits),
            _ => None,
        }
    }

    /// Bierze z `fields` każde czytelne pole po kolei. `kept` to pola, które już są.
    fn mend_fields(
        &mut self,
        fields: &Map<String, Value>,
        mut kept: Map<String, Value>,
        path: &str,
        default: Option<&Value>,
        fits: &Fits<'_>,
    ) -> Option<Value> {
        let known = self.lost.len();
        for name in kept.keys() {
            if !fields.contains_key(name) && required(&format!("{path}.{name}")) {
                return None;
            }
        }
        for (name, value) in fields {
            let with = |value: &Value| {
                let mut all = kept.clone();
                all.insert(name.clone(), value.clone());
                fits(&Value::Object(all))
            };
            let path = format!("{path}.{name}");
            let default = default.and_then(|default| default.get(name));
            if let Some(value) = self.mend(value, &path, default, &with) {
                kept.insert(name.clone(), value);
                continue;
            }
            if required(&path) {
                self.lost.truncate(known);
                return None;
            }
            if let Some(value) = switched_off(&path, default).filter(|value| with(value)) {
                kept.insert(name.clone(), value);
            }
            self.lost.push(path);
        }
        Some(Value::Object(kept))
    }

    fn mend_list(&mut self, items: &[Value], path: &str, fits: &Fits<'_>) -> Option<Value> {
        if !fits(&Value::Array(Vec::new())) {
            return None;
        }
        let mut kept = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let with = |item: &Value| {
                let mut all = kept.clone();
                all.push(item.clone());
                fits(&Value::Array(all))
            };
            let path = format!("{path} #{}", index + 1);
            match self.mend(item, &path, None, &with) {
                Some(item) => kept.push(item),
                None => self.lost.push(path),
            }
        }
        Some(Value::Array(kept))
    }

    /// Obiekt z polami wymaganymi: szuka jednego pola, od którego zależy odczyt całości.
    fn mend_one_field(
        &mut self,
        fields: &Map<String, Value>,
        path: &str,
        default: Option<&Value>,
        fits: &Fits<'_>,
    ) -> Option<Value> {
        for (name, value) in fields {
            let path = format!("{path}.{name}");
            let default = default.and_then(|default| default.get(name));
            let with = |value: &Value| {
                let mut all = fields.clone();
                all.insert(name.clone(), value.clone());
                Value::Object(all)
            };
            let known = self.lost.len();
            if let Some(value) = self.mend(value, &path, default, &|value| fits(&with(value))) {
                return Some(with(&value));
            }
            self.lost.truncate(known);
            let other = if let Some(default) = default {
                with(default)
            } else {
                let mut rest = fields.clone();
                rest.remove(name);
                Value::Object(rest)
            };
            if !path.ends_with(RADIO_CONNECTION) && fits(&other) {
                self.lost.push(path);
                return Some(other);
            }
        }
        None
    }
}

/// Wartości, które program odczytał, ale których nie przyjmuje (`AppConfig::validate`): port
/// wspólnego CAT, czasy odpytywania radia, radio bez poprawnych ustawień.
pub fn mend_values(config: &mut AppConfig) -> Vec<String> {
    let mut lost = Vec::new();
    if config.cat_sharing_enabled && config.cat_sharing_port == super::station::REST_PORT {
        config.cat_sharing_port = AppConfig::default().cat_sharing_port;
        lost.push("cat_sharing_port".to_string());
    }
    if let Some(station) = &mut config.cat_station
        && station.schema_version == CURRENT_SCHEMA_VERSION
        && station.validate().is_err()
    {
        mend_radios(station, &mut lost);
    }
    lost
}

fn mend_radios(station: &mut CatStationConfig, lost: &mut Vec<String>) {
    let mut ids = BTreeSet::new();
    let mut number = 0;
    station.rigs.retain_mut(|rig| {
        number += 1;
        let path = format!("cat_station.rigs #{number}");
        if rig.validate().is_err() {
            // Dobra wartość zostaje: najpierw próba z jednym czasem, na końcu z oboma.
            for (poll, timeout) in [(true, false), (false, true), (true, true)] {
                let mut mended = rig.clone();
                let mut names = Vec::new();
                if poll {
                    mended.poll_interval_ms = default_poll_interval_ms();
                    names.push(format!("{path}.poll_interval_ms"));
                }
                if timeout {
                    mended.command_timeout_ms = default_command_timeout_ms();
                    names.push(format!("{path}.command_timeout_ms"));
                }
                if mended.validate().is_ok() {
                    *rig = mended;
                    lost.extend(names);
                    break;
                }
            }
        }
        let kept = rig.validate().is_ok() && ids.insert(rig.id.clone());
        if !kept {
            lost.push(path);
        }
        kept
    });
    for (target, name) in [
        (&mut station.active_rx, "cat_station.active_rx"),
        (&mut station.active_tx, "cat_station.active_tx"),
    ] {
        if (target.as_ref()).is_some_and(|target| !ids.contains(&target.rig_id)) {
            *target = None;
            lost.push(name.to_string());
        }
    }
}

/// Ustawienia z pliku `path` o treści `data`; naprawa zostaje zapisana w [`AppConfig::repair`],
/// a plik dostaje kopię. Ustawień z nowszego schematu program nie naprawia.
pub(super) fn load(data: &str, path: &Path) -> Result<AppConfig, serde_json::Error> {
    let (mut config, mut lost) = read(data)?;
    if config.schema_version > super::station::CURRENT_CONFIG_SCHEMA_VERSION {
        return Ok(config);
    }
    lost.extend(mend_values(&mut config));
    if !lost.is_empty() {
        let copy = keep_copy(path);
        if let Err(e) = &copy {
            log::warn!("no copy of the damaged settings: {e}");
        }
        let copy = copy.ok();
        config.repair = Some(Box::new(SettingsRepair { lost, copy }));
    }
    Ok(config)
}

/// Pola z hasłami i kluczami, które ustawienia sprzed pęku kluczy miały wprost w pliku.
const SECRET_FIELDS: [&str; 13] = [
    "lan_sync_secret",
    "lotw_password",
    "qrz_password",
    "qrz_api_key",
    "eqsl_password",
    "clublog_password",
    "clublog_api_key",
    "clublog_token",
    "cloudlog_api_key",
    "rest_api_key",
    "hrdlog_upload_code",
    "hamqth_password",
    "password",
];

/// Treść pliku z pustymi hasłami (`RG-3-LOW-02`). Plik może nie być poprawnym JSON, więc pola
/// szuka w tekście: `"nazwa" : "wartość"`. Reszta zostaje znak w znak.
fn without_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let Some(length) = string_length(&rest[start..]) else {
            break;
        };
        let (name, after) = (&rest[start..start + length], &rest[start + length..]);
        out.push_str(&rest[..start + length]);
        rest = after;
        let secret = SECRET_FIELDS.contains(&name.trim_matches('"'));
        let value = after.trim_start();
        let Some(value) = value
            .strip_prefix(':')
            .filter(|_| secret)
            .map(str::trim_start)
        else {
            continue;
        };
        let end = if value.starts_with('"') {
            string_length(value).unwrap_or(value.len())
        } else if value.starts_with("null") {
            continue;
        } else {
            value.find([',', '}', '\n']).unwrap_or(value.len())
        };
        out.push_str(&after[..after.len() - value.len()]);
        out.push_str("\"\"");
        rest = &value[end..];
    }
    out.push_str(rest);
    out
}

/// Długość napisu JSON razem z cudzysłowami; `None`, gdy się nie kończy.
fn string_length(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// Kopia pliku ustawień obok niego: `station_config.damaged-<czas>.json`, bez haseł i tylko dla
/// tego użytkownika. Ten sam plik wczytany drugi raz nie dostaje drugiej kopii.
///
/// # Errors
/// Nie da się odczytać pliku albo zapisać kopii.
pub fn keep_copy(path: &Path) -> std::io::Result<PathBuf> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let prefix = format!("{stem}.damaged-");
    let data = std::fs::read(path)?;
    let data = without_secrets(&String::from_utf8_lossy(&data)).into_bytes();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let copy = entry.path();
        if entry.file_name().to_string_lossy().starts_with(&prefix)
            && std::fs::read(&copy).is_ok_and(|kept| kept == data)
        {
            return Ok(copy);
        }
    }
    let now = jiff::Timestamp::now().strftime("%Y%m%d-%H%M%S");
    let free = (1..100).map(|number| match number {
        1 => folder.join(format!("{prefix}{now}.json")),
        _ => folder.join(format!("{prefix}{now}-{number}.json")),
    });
    let copy = free
        .into_iter()
        .find(|copy| !copy.exists())
        .ok_or(std::io::ErrorKind::AlreadyExists)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (options.open(&copy)).and_then(|mut file| {
        std::io::Write::write_all(&mut file, &data)?;
        file.sync_all()
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&copy);
    }
    written.map(|()| copy)
}

#[cfg(test)]
#[path = "config_repair_tests.rs"]
mod tests;
