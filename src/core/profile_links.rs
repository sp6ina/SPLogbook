// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nazwane zestawy ustawień radia (CAT) i klucza CW oraz to, co profil układu zmienia poza
//! układem (`v1.6.0` #2, `2B`).
//!
//! Profil wskazuje zestaw po nazwie. Brak wskazania niczego nie zmienia, a brakujący zestaw
//! jest zgłaszany: program nigdy nie podstawia innego radia.

use crate::core::cat_config::{CatStationConfig, KnsLogins};
use crate::core::station::{AppConfig, CwConfig, WorkspaceProfile};
use serde::{Deserialize, Serialize};

/// Najdłuższa nazwa zestawu, w znakach.
pub const MAX_SET_NAME_CHARS: usize = 64;
/// Najwięcej nazw wtyczek przyjmowanych z pliku układu.
pub const MAX_IMPORTED_PLUGINS: usize = 200;

/// Ustawienia połączenia z radiem: wszystko, od czego zależy, z czym łączy się CAT.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatSettings {
    pub backend: String,
    pub host: String,
    pub port: u16,
    pub poll_rate_ms: u64,
    pub rig_model: String,
    pub serial_port: String,
    pub baud_rate: u32,
    pub rig_id: u32,
    pub auto_start_rigctld: bool,
    pub hamlib_source: String,
    pub custom_rigctld_path: String,
    pub tci_host: String,
    pub tci_port: u16,
    pub station: Option<CatStationConfig>,
    #[serde(skip_serializing_if = "KnsLogins::is_empty")]
    pub kenwood_lan_logins: KnsLogins,
}

impl CatSettings {
    #[must_use]
    pub fn of(config: &AppConfig) -> Self {
        Self {
            backend: config.cat_backend.clone(),
            host: config.cat_host.clone(),
            port: config.cat_port,
            poll_rate_ms: config.cat_poll_rate_ms,
            rig_model: config.cat_rig_model.clone(),
            serial_port: config.cat_serial_port.clone(),
            baud_rate: config.cat_baud_rate,
            rig_id: config.cat_rig_id,
            auto_start_rigctld: config.cat_auto_start_rigctld,
            hamlib_source: config.cat_hamlib_source.clone(),
            custom_rigctld_path: config.cat_custom_rigctld_path.clone(),
            tci_host: config.tci_host.clone(),
            tci_port: config.tci_port,
            station: config.cat_station.clone(),
            kenwood_lan_logins: config.kenwood_lan_logins.clone(),
        }
    }

    pub fn write_to(self, config: &mut AppConfig) {
        config.cat_backend = self.backend;
        config.cat_host = self.host;
        config.cat_port = self.port;
        config.cat_poll_rate_ms = self.poll_rate_ms;
        config.cat_rig_model = self.rig_model;
        config.cat_serial_port = self.serial_port;
        config.cat_baud_rate = self.baud_rate;
        config.cat_rig_id = self.rig_id;
        config.cat_auto_start_rigctld = self.auto_start_rigctld;
        config.cat_hamlib_source = self.hamlib_source;
        config.cat_custom_rigctld_path = self.custom_rigctld_path;
        config.tci_host = self.tci_host;
        config.tci_port = self.tci_port;
        config.cat_station = self.station;
        config.kenwood_lan_logins = self.kenwood_lan_logins;
    }
}

/// Nazwany zestaw ustawień.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedSet<T> {
    pub name: String,
    pub settings: T,
}

/// Zestawy ustawień zapisane przez operatora.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationSets {
    pub cat: Vec<NamedSet<CatSettings>>,
    pub cw: Vec<NamedSet<CwConfig>>,
}

/// Rodzaj zestawu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetKind {
    Cat,
    Cw,
}

/// Dlaczego nazwa zestawu nie została zmieniona.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameError {
    Empty,
    Taken,
    NotFound,
}

impl std::fmt::Display for RenameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty name",
            Self::Taken => "the name is already used",
            Self::NotFound => "no such set",
        })
    }
}

impl std::error::Error for RenameError {}

/// Nazwa bez znaków sterujących i spacji na brzegach, najwyżej [`MAX_SET_NAME_CHARS`] znaków.
#[must_use]
pub fn clean_set_name(name: &str) -> String {
    let printable: String = name.chars().filter(|c| !c.is_control()).collect();
    let cut: String = printable.trim().chars().take(MAX_SET_NAME_CHARS).collect();
    cut.trim_end().to_string()
}

fn store<T>(sets: &mut Vec<NamedSet<T>>, name: String, settings: T) {
    match sets.iter_mut().find(|set| set.name == name) {
        Some(set) => set.settings = settings,
        None => sets.push(NamedSet { name, settings }),
    }
}

/// Zapisuje bieżące ustawienia pod nazwą; zestaw o tej nazwie jest zastępowany.
pub fn save_set(config: &mut AppConfig, kind: SetKind, name: &str) -> bool {
    let name = clean_set_name(name);
    if name.is_empty() {
        return false;
    }
    match kind {
        SetKind::Cat => {
            let current = CatSettings::of(config);
            store(&mut config.station_sets.cat, name, current);
        }
        SetKind::Cw => {
            let current = config.cw.clone();
            store(&mut config.station_sets.cw, name, current);
        }
    }
    true
}

/// Nazwy zestawów w kolejności zapisania.
pub fn set_names(config: &AppConfig, kind: SetKind) -> Vec<&str> {
    let sets = &config.station_sets;
    match kind {
        SetKind::Cat => sets.cat.iter().map(|set| set.name.as_str()).collect(),
        SetKind::Cw => sets.cw.iter().map(|set| set.name.as_str()).collect(),
    }
}

/// Zmienia nazwę zestawu razem ze wskazaniami w profilach układu.
pub fn rename_set(
    config: &mut AppConfig,
    kind: SetKind,
    old: &str,
    new: &str,
) -> Result<(), RenameError> {
    let new = clean_set_name(new);
    if new.is_empty() {
        return Err(RenameError::Empty);
    }
    let names = set_names(config, kind);
    let Some(index) = names.iter().position(|name| *name == old) else {
        return Err(RenameError::NotFound);
    };
    if new == old {
        return Ok(());
    }
    if names.contains(&new.as_str()) {
        return Err(RenameError::Taken);
    }
    match kind {
        SetKind::Cat => config.station_sets.cat[index].name.clone_from(&new),
        SetKind::Cw => config.station_sets.cw[index].name.clone_from(&new),
    }
    for profile in &mut config.workspace_profiles {
        let link = match kind {
            SetKind::Cat => &mut profile.cat_profile,
            SetKind::Cw => &mut profile.cw_profile,
        };
        if link.as_deref() == Some(old) {
            *link = Some(new.clone());
        }
    }
    Ok(())
}

/// Usuwa zestaw. Profile, które go wskazują, zgłoszą jego brak.
pub fn delete_set(config: &mut AppConfig, kind: SetKind, name: &str) {
    match kind {
        SetKind::Cat => config.station_sets.cat.retain(|set| set.name != name),
        SetKind::Cw => config.station_sets.cw.retain(|set| set.name != name),
    }
}

/// Co profil robi z jednym rodzajem ustawień.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SetChange {
    /// Profil niczego nie wskazuje.
    #[default]
    Keep,
    /// Wskazany zestaw jest już w użyciu.
    Same(String),
    /// Zmiana; `from` to nazwa zestawu równego bieżącym ustawieniom, jeśli jest taki.
    Switch { from: Option<String>, to: String },
    /// Nie ma takiego zestawu: ustawienia zostają.
    Missing(String),
}

impl SetChange {
    fn of<T: PartialEq>(link: Option<&str>, sets: &[NamedSet<T>], current: &T) -> Self {
        let Some(to) = link.filter(|name| !name.trim().is_empty()) else {
            return Self::Keep;
        };
        match sets.iter().find(|set| set.name == to) {
            None => Self::Missing(to.to_string()),
            Some(set) if set.settings == *current => Self::Same(to.to_string()),
            Some(_) => Self::Switch {
                from: sets
                    .iter()
                    .find(|set| set.settings == *current)
                    .map(|set| set.name.clone()),
                to: to.to_string(),
            },
        }
    }

    /// Zestaw, na który trzeba przełączyć.
    #[must_use]
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Switch { to, .. } => Some(to),
            _ => None,
        }
    }
}

/// Zmiana włączonych wtyczek.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginChange {
    pub turn_on: Vec<String>,
    pub turn_off: Vec<String>,
    /// Wtyczki z profilu, których nie ma w katalogu wtyczek.
    pub missing: Vec<String>,
}

/// Wszystko, co profil zmienia poza układem okien.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileChanges {
    pub cat: SetChange,
    pub cw: SetChange,
    pub plugins: PluginChange,
    /// Nazwy pochodzą z pliku i operator ich jeszcze nie potwierdził.
    pub unconfirmed: bool,
}

impl ProfileChanges {
    /// Porównuje profil z bieżącymi ustawieniami; `installed` to wczytane wtyczki.
    #[must_use]
    pub fn of(profile: &WorkspaceProfile, config: &AppConfig, installed: &[String]) -> Self {
        let sets = &config.station_sets;
        let mut plugins = PluginChange::default();
        if profile.switch_plugins {
            let wanted = |name: &String| profile.enabled_plugins.contains(name);
            for name in installed {
                let enabled = !config.disabled_plugins.contains(name);
                match (wanted(name), enabled) {
                    (true, false) => plugins.turn_on.push(name.clone()),
                    (false, true) => plugins.turn_off.push(name.clone()),
                    _ => {}
                }
            }
            let missing = profile.enabled_plugins.iter();
            plugins.missing = missing
                .filter(|name| !installed.contains(name))
                .cloned()
                .collect();
        }
        Self {
            cat: SetChange::of(
                profile.cat_profile.as_deref(),
                &sets.cat,
                &CatSettings::of(config),
            ),
            cw: SetChange::of(profile.cw_profile.as_deref(), &sets.cw, &config.cw),
            plugins,
            unconfirmed: profile.links_unconfirmed && profile.has_links(),
        }
    }

    /// Czy przed zastosowaniem trzeba pokazać operatorowi, co się zmieni.
    #[must_use]
    pub fn needs_question(&self) -> bool {
        let settled = |change: &SetChange| matches!(change, SetChange::Keep | SetChange::Same(_));
        self.unconfirmed
            || !settled(&self.cat)
            || !settled(&self.cw)
            || self.plugins != PluginChange::default()
    }

    /// Czy zmienia się radio albo klucz.
    #[must_use]
    pub fn touches_radio(&self) -> bool {
        self.cat.target().is_some() || self.cw.target().is_some()
    }
}

/// Zapisuje w konfiguracji, które wtyczki są wyłączone po zastosowaniu zmiany.
pub fn apply_plugin_change(config: &mut AppConfig, change: &PluginChange) {
    let disabled = &mut config.disabled_plugins;
    disabled.retain(|name| !change.turn_on.contains(name));
    for name in &change.turn_off {
        if !disabled.contains(name) {
            disabled.push(name.clone());
        }
    }
}

/// Włącza albo wyłącza jedną wtyczkę.
pub fn set_plugin_enabled(config: &mut AppConfig, name: &str, enabled: bool) {
    config.disabled_plugins.retain(|other| other != name);
    if !enabled {
        config.disabled_plugins.push(name.to_string());
    }
}

/// Porządkuje wskazania z pliku układu. Plik wnosi same nazwy, więc zanim cokolwiek włączą,
/// operator musi je potwierdzić.
pub fn distrust_links(profile: &mut WorkspaceProfile) {
    for link in [&mut profile.cat_profile, &mut profile.cw_profile] {
        *link = link
            .as_deref()
            .map(clean_set_name)
            .filter(|name| !name.is_empty());
    }
    let mut plugins: Vec<String> = Vec::new();
    for name in &profile.enabled_plugins {
        let name = clean_set_name(name);
        if !name.is_empty() && !plugins.contains(&name) && plugins.len() < MAX_IMPORTED_PLUGINS {
            plugins.push(name);
        }
    }
    profile.enabled_plugins = plugins;
    profile.links_unconfirmed = profile.has_links();
}

#[cfg(test)]
#[path = "profile_links_tests.rs"]
mod tests;
