// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Skróty klawiaturowe operatora (`v1.6.0` #2, `2B`): zapis różnic od wzoru, klawisze
//! zastrzeżone, konflikty i plik wymiany. Moduł nie zna ekranu ani listy akcji programu;
//! dostaje ją jako [`ActionDef`].

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Najwyżej tyle skrótów ma jedna akcja.
pub const SLOTS: usize = 2;
/// Największy plik skrótów, jaki program wczyta.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
const FILE_FORMAT: &str = "splogbook-shortcuts";
const FILE_VERSION: u32 = 1;

/// Kombinacja klawiszy zapisana jak na ekranie, np. `Ctrl+Shift+L`. Na macOS `Ctrl` to `Cmd`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Nazwa klawisza: `A`, `7`, `F5`, `PgUp`, `Esc`.
    pub key: String,
}

impl KeyCombo {
    /// Czyta zapis z ustawień albo pliku. Wielkość liter i kolejność modyfikatorów są dowolne.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop()?;
        if key.is_empty() || key.len() > 16 || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let mut combo = Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: canonical_key(key),
        };
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" => combo.ctrl = true,
                "alt" | "option" => combo.alt = true,
                "shift" => combo.shift = true,
                _ => return None,
            }
        }
        Some(combo)
    }

    fn function_key(&self) -> Option<u8> {
        self.key
            .strip_prefix('F')?
            .parse()
            .ok()
            .filter(|n| (1..=24).contains(n))
    }
}

/// `pgup` → `PgUp`, `f5` → `F5`, `l` → `L`; reszta jak w zapisie.
fn canonical_key(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "pgup" | "pageup" => "PgUp".to_string(),
        "pgdn" | "pagedown" => "PgDn".to_string(),
        "esc" | "escape" => "Esc".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        short if short.len() == 1 => short.to_ascii_uppercase(),
        function if function.starts_with('f') && function[1..].parse::<u8>().is_ok() => {
            function.to_ascii_uppercase()
        }
        _ => {
            let named = NAMED_KEYS.iter().find(|n| n.eq_ignore_ascii_case(key));
            named.map_or_else(|| key.to_string(), |name| (*name).to_string())
        }
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// Dlaczego kombinacji nie da się przypisać.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyIssue {
    /// `F7` z dowolnymi modyfikatorami należy do nadawania (`F-17`).
    Ptt,
    /// Klawisz pól tekstowych, okien albo systemu.
    Reserved,
    /// Wpisuje znak: litera lub cyfra bez `Ctrl`, `Alt`+litera, `AltGr` (`Ctrl+Alt`).
    TypesText,
    Unknown,
}

/// Sprawdza, czy kombinacja nadaje się na skrót. Dozwolone są klawisze funkcyjne oraz `Ctrl`
/// i `Ctrl+Shift` z literą, cyfrą `1`–`9`, `Enter`, `PgUp` i `PgDn`.
pub fn check_key(combo: &KeyCombo) -> Result<(), KeyIssue> {
    if let Some(number) = combo.function_key() {
        return match number {
            7 => Err(KeyIssue::Ptt),
            // `Alt+F4` zamyka okno, `Ctrl+Alt+F…` przełącza konsolę systemu Linux.
            4 if combo.alt => Err(KeyIssue::Reserved),
            _ if combo.alt && combo.ctrl => Err(KeyIssue::Reserved),
            _ => Ok(()),
        };
    }
    let single = combo.key.len() == 1;
    match combo.key.as_str() {
        _ if single && (combo.alt || !combo.ctrl) => Err(KeyIssue::TypesText),
        // Schowek, zaznaczenie, cofanie w polu tekstowym i powiększenie programu.
        "A" | "C" | "V" | "X" | "Z" | "0" => Err(KeyIssue::Reserved),
        _ if single => Ok(()),
        "Enter" | "PgUp" | "PgDn" if combo.ctrl && !combo.alt => Ok(()),
        key if NAMED_KEYS.contains(&key) => Err(KeyIssue::Reserved),
        _ => Err(KeyIssue::Unknown),
    }
}

/// Klawisze o nazwach dłuższych niż jeden znak, które zna program.
const NAMED_KEYS: [&str; 36] = [
    "Down",
    "Left",
    "Right",
    "Up",
    "Esc",
    "Tab",
    "Backspace",
    "Enter",
    "Insert",
    "Delete",
    "Home",
    "End",
    "PgUp",
    "PgDn",
    "Copy",
    "Cut",
    "Paste",
    "Space",
    "Colon",
    "Comma",
    "Minus",
    "Period",
    "Plus",
    "Equals",
    "Semicolon",
    "Backslash",
    "Slash",
    "Pipe",
    "Questionmark",
    "Exclamationmark",
    "OpenBracket",
    "CloseBracket",
    "OpenCurlyBracket",
    "CloseCurlyBracket",
    "Backtick",
    "Quote",
];

/// Miejsce, w którym działa skrót.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Entry,
    Contest,
    Table,
    Dialog,
}

impl Scope {
    /// Czy oba skróty mogą zadziałać w tej samej chwili. Skrót globalny działa wszędzie, więc
    /// lokalny z tym samym klawiszem go przesłania.
    #[must_use]
    pub fn overlaps(self, other: Self) -> bool {
        self == other || self == Self::Global || other == Self::Global
    }
}

/// Klawisze akcji; puste miejsce to brak skrótu.
pub type Keys = [Option<KeyCombo>; SLOTS];

/// Akcja programu ze wzorcowymi skrótami.
#[derive(Debug, Clone)]
pub struct ActionDef {
    pub id: &'static str,
    pub keys: Keys,
    /// Gdzie działa każdy ze skrótów.
    pub scopes: [Vec<Scope>; SLOTS],
    /// Skrótu nie da się zmienić: nadawanie (`F-17`) i `Esc` w oknie.
    pub locked: bool,
    /// Akcja nadaje albo otwiera nadawanie głosem.
    pub transmits: bool,
}

impl ActionDef {
    fn has(&self, combo: &KeyCombo) -> bool {
        self.keys.iter().flatten().any(|key| key == combo)
    }

    /// Czy akcja może mieć ten klawisz. Wzorcowy może zawsze, np. `Enter` w zawodach.
    fn accepts(&self, combo: &KeyCombo) -> Result<(), KeyIssue> {
        let undo = self.id == "redo" && combo.to_string() == "Ctrl+Shift+Z";
        if self.has(combo) || undo {
            return Ok(());
        }
        check_key(combo)
    }
}

/// Zmiany operatora zapisane w ustawieniach: tylko różnice od wzoru.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutPrefs {
    /// Akcja → klawisze; pusty tekst to puste miejsce, pusta lista wyłącza skrót.
    pub changes: BTreeMap<String, Vec<String>>,
    /// Akcje nadające, których nowy klawisz operator potwierdził.
    pub transmit_confirmed: BTreeSet<String>,
}

/// Wpis odrzucony przy czytaniu ustawień albo pliku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub action: String,
    pub key: String,
    pub reason: RejectReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    UnknownAction,
    Locked,
    Key(KeyIssue),
    TooMany,
    /// Klawisz ma już inna akcja.
    Conflict(&'static str),
    NotConfirmed,
}

/// Skrót innej akcji, z którym koliduje nowy klawisz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConflict {
    pub action: &'static str,
    pub slot: usize,
    pub combo: KeyCombo,
    pub scopes: Vec<Scope>,
}

/// Sprawdzona zmiana przed zapisem.
#[derive(Debug, Clone, Default)]
pub struct Proposal {
    pub conflicts: Vec<KeyConflict>,
    /// Zmiana, która odbiera klawisz innym akcjom; bez konfliktów to po prostu ta zmiana.
    pub taken: Option<Keymap>,
    /// Zmiana, w której druga akcja dostaje dotychczasowy klawisz.
    pub swapped: Option<Keymap>,
}

/// Bieżące klawisze wszystkich akcji.
#[derive(Debug, Clone, PartialEq)]
pub struct Keymap {
    /// W kolejności akcji programu.
    keys: Vec<(&'static str, Keys)>,
    transmit_confirmed: BTreeSet<String>,
    /// Wpisy nieznanych akcji (np. z nowszej wersji) zostają w ustawieniach.
    unknown: BTreeMap<String, Vec<String>>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::standard(&[])
    }
}

impl Keymap {
    #[must_use]
    pub fn standard(defs: &[ActionDef]) -> Self {
        Self {
            keys: defs.iter().map(|def| (def.id, def.keys.clone())).collect(),
            transmit_confirmed: BTreeSet::new(),
            unknown: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn keys(&self, action: &str) -> &Keys {
        const NONE: &Keys = &[None, None];
        let found = self.keys.iter().find(|(id, _)| *id == action);
        found.map_or(NONE, |(_, keys)| keys)
    }

    fn set(&mut self, action: &str, keys: Keys) {
        if let Some(entry) = self.keys.iter_mut().find(|(id, _)| *id == action) {
            entry.1 = keys;
        }
    }

    /// Wczytuje zmiany. Zły wpis jest odrzucany z powodem, a reszta działa; skróty nadawania
    /// i okien zostają wzorcowe bez względu na treść ustawień.
    #[must_use]
    pub fn load(defs: &[ActionDef], prefs: &ShortcutPrefs) -> (Self, Vec<Rejected>) {
        let mut map = Self::standard(defs);
        let mut rejected = Vec::new();
        for (action, wanted) in &prefs.changes {
            let mut reject = |key: &str, reason| {
                rejected.push(Rejected {
                    action: action.clone(),
                    key: key.to_string(),
                    reason,
                });
            };
            let Some(def) = defs.iter().find(|def| def.id == action) else {
                reject(&wanted.join(", "), RejectReason::UnknownAction);
                map.unknown.insert(action.clone(), wanted.clone());
                continue;
            };
            if def.locked {
                reject(&wanted.join(", "), RejectReason::Locked);
                continue;
            }
            if let Some(extra) = wanted.get(SLOTS) {
                reject(extra, RejectReason::TooMany);
            }
            let mut keys: Keys = [None, None];
            let mut bad = false;
            for (slot, text) in wanted.iter().take(SLOTS).enumerate() {
                if text.trim().is_empty() {
                    continue;
                }
                let combo = KeyCombo::parse(text).ok_or(KeyIssue::Unknown);
                match combo.and_then(|combo| def.accepts(&combo).map(|()| combo)) {
                    Ok(combo) if keys.contains(&Some(combo.clone())) => {}
                    Ok(combo) => keys[slot] = Some(combo),
                    Err(issue) => {
                        bad = true;
                        reject(text, RejectReason::Key(issue));
                    }
                }
            }
            // Same złe klawisze to nie jest prośba o wyłączenie skrótu.
            if bad && keys == [None, None] {
                continue;
            }
            let confirmed = prefs.transmit_confirmed.contains(action);
            if def.transmits && !confirmed && new_keys(&def.keys, &keys) {
                reject(&wanted.join(", "), RejectReason::NotConfirmed);
                continue;
            }
            if confirmed {
                map.transmit_confirmed.insert(action.clone());
            }
            map.set(action, keys);
        }
        while let Some((loser, combo, other)) = map.first_conflict(defs) {
            rejected.push(Rejected {
                action: loser.to_string(),
                key: combo.to_string(),
                reason: RejectReason::Conflict(other),
            });
            let standard = defs.iter().find(|def| def.id == loser);
            map.set(
                loser,
                standard.map(|def| def.keys.clone()).unwrap_or_default(),
            );
        }
        (map, rejected)
    }

    /// Pierwsza para akcji z tym samym klawiszem, której nie ma we wzorze: zmieniona akcja,
    /// klawisz i ta druga.
    fn first_conflict(&self, defs: &[ActionDef]) -> Option<(&'static str, KeyCombo, &'static str)> {
        for def in defs {
            if self.keys(def.id) == &def.keys {
                continue;
            }
            if let Some(conflict) = self.conflicts_of(defs, def).into_iter().next() {
                return Some((def.id, conflict.combo, conflict.action));
            }
        }
        None
    }

    /// Skróty innych akcji, które kolidują z klawiszami `def`. Pary ze wzoru, np. `F1` pomocy
    /// i makra zawodów, są zamierzone.
    fn conflicts_of(&self, defs: &[ActionDef], def: &ActionDef) -> Vec<KeyConflict> {
        let mut found = Vec::new();
        for (slot, combo) in self.keys(def.id).iter().enumerate() {
            let Some(combo) = combo else { continue };
            for other in defs.iter().filter(|other| other.id != def.id) {
                for (other_slot, other_combo) in self.keys(other.id).iter().enumerate() {
                    let overlap = def.scopes[slot]
                        .iter()
                        .any(|a| other.scopes[other_slot].iter().any(|b| a.overlaps(*b)));
                    if other_combo.as_ref() == Some(combo)
                        && overlap
                        && !(def.has(combo) && other.has(combo))
                    {
                        found.push(KeyConflict {
                            action: other.id,
                            slot: other_slot,
                            combo: combo.clone(),
                            scopes: other.scopes[other_slot].clone(),
                        });
                    }
                }
            }
        }
        found
    }

    /// Sprawdza nowe klawisze akcji przed zapisem.
    pub fn propose(
        &self,
        defs: &[ActionDef],
        action: &str,
        keys: Keys,
    ) -> Result<Proposal, KeyIssue> {
        let Some(def) = defs.iter().find(|def| def.id == action) else {
            return Err(KeyIssue::Unknown);
        };
        if def.locked {
            return Err(KeyIssue::Ptt);
        }
        for combo in keys.iter().flatten() {
            def.accepts(combo)?;
        }
        let mut keys = keys;
        if keys[0].is_some() && keys[0] == keys[1] {
            keys[1] = None;
        }
        let before = self.keys(action).clone();
        let mut wanted = self.clone();
        wanted.set(action, keys.clone());
        let conflicts = wanted.conflicts_of(defs, def);

        let locked = |id: &str| defs.iter().any(|def| def.id == id && def.locked);
        let mut taken = wanted.clone();
        for conflict in &conflicts {
            let mut others = taken.keys(conflict.action).clone();
            others[conflict.slot] = None;
            taken.set(conflict.action, others);
        }
        let taken = (!conflicts.iter().any(|c| locked(c.action))).then_some(taken);

        let freed: Vec<&KeyCombo> = before
            .iter()
            .flatten()
            .filter(|combo| !keys.contains(&Some((*combo).clone())))
            .collect();
        let swapped = match (conflicts.as_slice(), freed.as_slice()) {
            ([conflict], [old]) if taken.is_some() => {
                let mut map = wanted;
                let mut others = map.keys(conflict.action).clone();
                others[conflict.slot] = Some((*old).clone());
                map.set(conflict.action, others);
                let other = defs.iter().find(|def| def.id == conflict.action);
                other
                    .filter(|other| {
                        other.accepts(old).is_ok()
                            && map.conflicts_of(defs, other).is_empty()
                            && map.conflicts_of(defs, def).is_empty()
                    })
                    .map(|_| map)
            }
            _ => None,
        };
        Ok(Proposal {
            conflicts,
            taken,
            swapped,
        })
    }

    /// Akcje nadające, które w `new` dostają klawisz inny niż teraz i niż we wzorze.
    #[must_use]
    pub fn transmit_changes(&self, defs: &[ActionDef], new: &Self) -> Vec<&'static str> {
        let changed = |def: &&ActionDef| {
            let known: Vec<_> = self.keys(def.id).iter().chain(&def.keys).collect();
            def.transmits
                && new
                    .keys(def.id)
                    .iter()
                    .any(|key| key.is_some() && !known.contains(&key))
        };
        defs.iter().filter(changed).map(|def| def.id).collect()
    }

    /// Zapamiętuje zgodę operatora na nowe klawisze akcji nadających.
    pub fn confirm_transmit(&mut self, actions: &[&'static str]) {
        let actions = actions.iter().map(|action| (*action).to_string());
        self.transmit_confirmed.extend(actions);
    }

    /// Różnice do pokazania przed zapisem: akcja, klawisze teraz i po zmianie.
    #[must_use]
    pub fn differences(&self, new: &Self) -> Vec<(&'static str, Keys, Keys)> {
        let rows = self.keys.iter().map(|(id, keys)| (*id, keys, new.keys(id)));
        rows.filter(|(_, before, after)| before != after)
            .map(|(id, before, after)| (id, before.clone(), after.clone()))
            .collect()
    }

    /// Różnice od wzoru do zapisania w ustawieniach.
    #[must_use]
    pub fn prefs(&self, defs: &[ActionDef]) -> ShortcutPrefs {
        let mut changes = self.unknown.clone();
        let mut transmit_confirmed = BTreeSet::new();
        for def in defs {
            let keys = self.keys(def.id);
            if keys == &def.keys {
                continue;
            }
            let mut texts: Vec<String> = keys
                .iter()
                .map(|key| key.as_ref().map(ToString::to_string).unwrap_or_default())
                .collect();
            while texts.last().is_some_and(String::is_empty) {
                texts.pop();
            }
            changes.insert(def.id.to_string(), texts);
            if self.transmit_confirmed.contains(def.id) {
                transmit_confirmed.insert(def.id.to_string());
            }
        }
        ShortcutPrefs {
            changes,
            transmit_confirmed,
        }
    }
}

/// Czy `keys` ma klawisz, którego nie ma we wzorze.
fn new_keys(standard: &Keys, keys: &Keys) -> bool {
    keys.iter()
        .any(|key| key.is_some() && !standard.contains(key))
}

/// Plik wymiany skrótów.
#[derive(Debug, Serialize, Deserialize)]
struct ShortcutFile {
    format: String,
    version: u32,
    changes: BTreeMap<String, Vec<String>>,
}

#[derive(Debug)]
pub enum ShortcutFileError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Format,
    Version(u32),
    TooLarge,
}

impl fmt::Display for ShortcutFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Json(e) => e.fmt(f),
            Self::Format => f.write_str("not a shortcut file"),
            Self::Version(version) => write!(f, "unsupported file version {version}"),
            Self::TooLarge => f.write_str("file too large"),
        }
    }
}

impl std::error::Error for ShortcutFileError {}

impl From<std::io::Error> for ShortcutFileError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for ShortcutFileError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

/// Treść pliku z różnicami od wzoru. Zgody na klawisze nadające nie są przenoszone.
pub fn write_file(path: &std::path::Path, prefs: &ShortcutPrefs) -> Result<(), ShortcutFileError> {
    let file = ShortcutFile {
        format: FILE_FORMAT.to_string(),
        version: FILE_VERSION,
        changes: prefs.changes.clone(),
    };
    std::fs::write(path, serde_json::to_string_pretty(&file)?)?;
    Ok(())
}

/// Czyta plik. Klawisze akcji nadających przechodzą dalej jako potwierdzone tylko do podglądu:
/// zapis i tak wymaga zgody operatora ([`Keymap::transmit_changes`]).
pub fn read_file(path: &std::path::Path) -> Result<ShortcutPrefs, ShortcutFileError> {
    if std::fs::metadata(path)?.len() > MAX_FILE_BYTES {
        return Err(ShortcutFileError::TooLarge);
    }
    let file: ShortcutFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    if file.format != FILE_FORMAT {
        return Err(ShortcutFileError::Format);
    }
    if file.version != FILE_VERSION {
        return Err(ShortcutFileError::Version(file.version));
    }
    Ok(ShortcutPrefs {
        transmit_confirmed: file.changes.keys().cloned().collect(),
        changes: file.changes,
    })
}

/// Zestaw „jak N1MM+”: tylko klawisze opisane w dokumentacji programu
/// (`https://n1mmwp.hamdocs.com/setup/keyboard-shortcuts/`), dla akcji, które program ma,
/// i różne od wzoru. `Ctrl+W`, `Ctrl+F`, `Ctrl+K`, `Ctrl+Enter`, makra i `Enter` są już takie
/// same.
#[must_use]
pub fn n1mm_prefs() -> ShortcutPrefs {
    let changes = [
        // Edycja ostatniego QSO; ponowienie ustępuje miejsca.
        ("edit_last_qso", vec!["Ctrl+Y"]),
        ("redo", vec!["Ctrl+Shift+Z"]),
        // Spot do klastra; profile stacji zostają bez skrótu.
        ("send_spot", vec!["F6", "Ctrl+P"]),
        ("open_profiles", vec![]),
        // Okno dziennika; zapis QSO zostaje pod `F2`.
        ("focus_log", vec!["Ctrl+L"]),
        ("save_qso", vec!["F2"]),
    ];
    ShortcutPrefs {
        changes: changes
            .into_iter()
            .map(|(id, keys)| (id.to_string(), keys.into_iter().map(String::from).collect()))
            .collect(),
        transmit_confirmed: BTreeSet::new(),
    }
}

#[cfg(test)]
#[path = "shortcuts_tests.rs"]
mod tests;
