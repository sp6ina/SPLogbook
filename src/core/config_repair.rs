// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Plik ustawień z jedną złą wartością: ta wartość wraca do domyślnej, reszta zostaje
//! (`G-10-MED-01`). Radio z nieczytelnym sposobem połączenia nie dostaje zgadywanych ustawień,
//! tylko wypada z listy.

use super::cat_config::{
    CURRENT_SCHEMA_VERSION, CatStationConfig, default_command_timeout_ms, default_poll_interval_ms,
};
use super::station::AppConfig;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Część ustawień radia, której wartości nie zastępują pojedyncze wartości domyślne.
const RADIO_CONNECTION: &str = ".backend";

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
        match mender.mend(&value, &name, defaults.get(&name), &fits) {
            Some(value) => {
                kept.insert(name, value);
            }
            None => mender.lost.push(name),
        }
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
        if path.ends_with(RADIO_CONNECTION) {
            return None;
        }
        match value {
            Value::Array(items) => self.mend_list(items, path, fits),
            Value::Object(fields) if fits(&Value::Object(Map::new())) => {
                let mut kept = Map::new();
                for (name, value) in fields {
                    let with = |value: &Value| {
                        let mut all = kept.clone();
                        all.insert(name.clone(), value.clone());
                        fits(&Value::Object(all))
                    };
                    let path = format!("{path}.{name}");
                    let default = default.and_then(|default| default.get(name));
                    match self.mend(value, &path, default, &with) {
                        Some(value) => {
                            kept.insert(name.clone(), value);
                        }
                        None => self.lost.push(path),
                    }
                }
                Some(Value::Object(kept))
            }
            Value::Object(fields) => self.mend_one_field(fields, path, default, fits),
            _ => None,
        }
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
            let mut mended = rig.clone();
            mended.poll_interval_ms = default_poll_interval_ms();
            mended.command_timeout_ms = default_command_timeout_ms();
            if mended.validate().is_ok() {
                *rig = mended;
                lost.push(format!(
                    "{path}.poll_interval_ms, {path}.command_timeout_ms"
                ));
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

/// Kopia pliku ustawień obok niego: `station_config.damaged-<czas>.json`. Ten sam plik wczytany
/// drugi raz nie dostaje drugiej kopii.
///
/// # Errors
/// Nie da się odczytać pliku albo zapisać kopii.
pub fn keep_copy(path: &Path) -> std::io::Result<PathBuf> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let prefix = format!("{stem}.damaged-");
    let data = std::fs::read(path)?;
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
    std::fs::copy(path, &copy)?;
    Ok(copy)
}

#[cfg(test)]
#[path = "config_repair_tests.rs"]
mod tests;
