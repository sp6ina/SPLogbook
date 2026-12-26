// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Akcje programu jako wiersze okna skrótów i budowa rejestru z klawiszy operatora
//! (`v1.6.0` #2, `2B`). Reguły są w [`crate::core::shortcuts`].

use crate::core::i18n::{Language, key, tr};
use crate::core::shortcuts::{ActionDef, KeyCombo, Keymap, Keys, SLOTS, Scope};
use crate::gui::shortcuts::{
    AppAction, ConflictPolicy, ModalPolicy, ShortcutBinding, ShortcutContext, ShortcutRegistry,
};
use eframe::egui::{Key, KeyboardShortcut, Modifiers};
use std::borrow::Cow;
use std::sync::LazyLock;

impl AppAction {
    /// Wszystkie akcje w kolejności okna skrótów.
    pub const ALL: [Self; 55] = [
        Self::SaveQso,
        Self::NewQso,
        Self::WipeQso,
        Self::EditLastQso,
        Self::LookupQrz,
        Self::BestSuggestion,
        Self::ToggleManualTime,
        Self::EntrySplit,
        Self::FocusLog,
        Self::EditCell,
        Self::Undo,
        Self::Redo,
        Self::RefreshLog,
        Self::FocusFilter,
        Self::ImportAdif,
        Self::ExportCsv,
        Self::SaveConfig,
        Self::SendSpot,
        Self::NextNeededSpot,
        Self::PreviousNeededSpot,
        Self::ToggleTxState,
        Self::HaltDigitalTx,
        Self::FinishDigitalTx,
        Self::CallQueued,
        Self::CallNextQueued,
        Self::FetchFromFldigi,
        Self::ToggleCluster,
        Self::ToggleBandmap,
        Self::ToggleWorldMap,
        Self::ToggleCwTerminal,
        Self::ToggleVoiceKeyer,
        Self::PttOn,
        Self::PttOff,
        Self::ContestSaveQso,
        Self::ContestWipeQso,
        Self::ToggleContestMode,
        Self::ContestMacro(0),
        Self::ContestMacro(1),
        Self::ContestMacro(2),
        Self::ContestMacro(3),
        Self::ContestMacro(4),
        Self::ContestMacro(5),
        Self::ContestMacro(6),
        Self::ContestMacro(7),
        Self::OpenCommandPalette,
        Self::ToggleShortcutsHelp,
        Self::OpenManual,
        Self::OpenStats,
        Self::OpenProfiles,
        Self::PreviousWorkspacePage,
        Self::NextWorkspacePage,
        Self::CycleTheme,
        Self::ToggleFullscreen,
        Self::QuitApp,
        Self::EscapeCloseContext,
    ];

    /// Stała nazwa w ustawieniach i pliku skrótów.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::OpenStats => "open_stats",
            Self::ToggleShortcutsHelp => "shortcuts_help",
            Self::SaveQso => "save_qso",
            Self::EntrySplit => "entry_split",
            Self::BestSuggestion => "best_suggestion",
            Self::ToggleManualTime => "manual_time",
            Self::WipeQso => "wipe_qso",
            Self::LookupQrz => "callbook_lookup",
            Self::RefreshLog => "refresh_log",
            Self::SendSpot => "send_spot",
            Self::PttOn => "ptt_on",
            Self::PttOff => "ptt_off",
            Self::ToggleVoiceKeyer => "voice_keyer",
            Self::ToggleFullscreen => "fullscreen",
            Self::OpenManual => "manual",
            Self::OpenCommandPalette => "command_palette",
            Self::SaveConfig => "save_config",
            Self::QuitApp => "quit",
            Self::FocusFilter => "filter",
            Self::NewQso => "new_qso",
            Self::ToggleCluster => "cluster",
            Self::ToggleBandmap => "bandmap",
            Self::ToggleWorldMap => "world_map",
            Self::ToggleCwTerminal => "cw_terminal",
            Self::OpenProfiles => "open_profiles",
            Self::ExportCsv => "export_csv",
            Self::ImportAdif => "import_adif",
            Self::CycleTheme => "cycle_theme",
            Self::FocusLog => "focus_log",
            Self::EditCell => "edit_cell",
            Self::EditLastQso => "edit_last_qso",
            Self::EscapeCloseContext => "close_dialog",
            Self::ContestSaveQso => "contest_save",
            Self::ContestWipeQso => "contest_wipe",
            Self::ContestMacro(0) => "contest_macro_1",
            Self::ContestMacro(1) => "contest_macro_2",
            Self::ContestMacro(2) => "contest_macro_3",
            Self::ContestMacro(3) => "contest_macro_4",
            Self::ContestMacro(4) => "contest_macro_5",
            Self::ContestMacro(5) => "contest_macro_6",
            Self::ContestMacro(6) => "contest_macro_7",
            Self::ContestMacro(_) => "contest_macro_8",
            Self::ToggleContestMode => "contest_mode",
            Self::PreviousWorkspacePage => "previous_page",
            Self::NextWorkspacePage => "next_page",
            Self::PreviousNeededSpot => "previous_needed_spot",
            Self::NextNeededSpot => "next_needed_spot",
            Self::ToggleTxState => "toggle_tx_state",
            Self::HaltDigitalTx => "halt_digital_tx",
            Self::FinishDigitalTx => "finish_digital_tx",
            Self::CallQueued => "call_queued",
            Self::CallNextQueued => "call_next_queued",
            Self::FetchFromFldigi => "fetch_from_fldigi",
        }
    }

    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    /// Akcja nadaje, każe nadawać WSJT-X / JTDX albo otwiera nadawanie głosem. Jej nowy klawisz wymaga zgody operatora,
    /// a w osobnym oknie Mini HUD nie działa, bo bramki nadawania dotyczą głównego okna.
    #[must_use]
    pub const fn transmits(self) -> bool {
        matches!(
            self,
            Self::PttOn
                | Self::PttOff
                | Self::ContestMacro(_)
                | Self::ContestSaveQso
                | Self::ToggleVoiceKeyer
                | Self::CallQueued
                | Self::CallNextQueued
        )
    }

    /// Skrótu nie da się zmienić.
    const fn locked(self) -> bool {
        matches!(self, Self::PttOn | Self::PttOff | Self::EscapeCloseContext)
    }
}

/// Zapis klawisza egui jako tekst skrótu.
#[must_use]
pub fn combo_of(key: Key, modifiers: Modifiers) -> KeyCombo {
    KeyCombo {
        ctrl: modifiers.command || modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
        key: match key {
            Key::PageUp => "PgUp",
            Key::PageDown => "PgDn",
            Key::Escape => "Esc",
            other => other.name(),
        }
        .to_string(),
    }
}

/// Skrót egui; `None` dla klawisza, którego egui nie zna.
#[must_use]
pub fn shortcut_of(combo: &KeyCombo) -> Option<KeyboardShortcut> {
    let key = match combo.key.as_str() {
        "PgUp" => Key::PageUp,
        "PgDn" => Key::PageDown,
        "Esc" => Key::Escape,
        name => Key::from_name(name)?,
    };
    let mut modifiers = Modifiers::NONE;
    for (on, modifier) in [
        (combo.ctrl, Modifiers::COMMAND),
        (combo.alt, Modifiers::ALT),
        (combo.shift, Modifiers::SHIFT),
    ] {
        if on {
            modifiers = modifiers.plus(modifier);
        }
    }
    Some(KeyboardShortcut::new(modifiers, key))
}

const fn scope_of(context: ShortcutContext) -> Scope {
    match context {
        ShortcutContext::MainQsoEntry | ShortcutContext::QsoEntry => Scope::Entry,
        ShortcutContext::ContestQsoEntry | ShortcutContext::Contest => Scope::Contest,
        ShortcutContext::LogTable => Scope::Table,
        ShortcutContext::ModalDialog => Scope::Dialog,
        _ => Scope::Global,
    }
}

fn combo_of_binding(binding: &ShortcutBinding) -> KeyCombo {
    combo_of(binding.shortcut.logical_key, binding.shortcut.modifiers)
}

/// Akcje ze wzorcowymi klawiszami, odczytane z rejestru wzorcowego.
pub fn definitions() -> &'static [ActionDef] {
    static DEFINITIONS: LazyLock<Vec<ActionDef>> =
        LazyLock::new(|| AppAction::ALL.into_iter().map(definition).collect());
    &DEFINITIONS
}

fn definition(action: AppAction) -> ActionDef {
    let mut keys: Keys = [None, None];
    let mut scopes = [Vec::new(), Vec::new()];
    for binding in ShortcutRegistry::standard().bindings() {
        if binding.action != action {
            continue;
        }
        let combo = Some(combo_of_binding(binding));
        let slot = (0..SLOTS).find(|&slot| keys[slot] == combo || keys[slot].is_none());
        if let Some(slot) = slot {
            keys[slot] = combo;
            scopes[slot].push(scope_of(binding.context));
        }
    }
    if scopes[0].is_empty() {
        scopes[0].push(match action {
            AppAction::ToggleTxState
            | AppAction::HaltDigitalTx
            | AppAction::FinishDigitalTx
            | AppAction::CallQueued
            | AppAction::CallNextQueued
            | AppAction::FetchFromFldigi => Scope::Global,
            // Makro 7 nie ma wzorcowego klawisza, bo `F7` należy do nadawania.
            _ => Scope::Contest,
        });
    }
    let [first, second] = &mut scopes;
    if second.is_empty() {
        second.clone_from(first);
    }
    ActionDef {
        id: action.id(),
        keys,
        scopes,
        locked: action.locked(),
        transmits: action.transmits(),
    }
}

impl ShortcutRegistry {
    /// Rejestr z klawiszami operatora. Zasady każdego skrótu (kontekst, priorytet, blokady w
    /// oknie i podczas pisania) są wzorcowe, zmienia się tylko klawisz.
    #[must_use]
    pub fn from_keymap(map: &Keymap) -> Self {
        let standard = Self::standard();
        let mut registry = Self::new();
        for binding in standard.bindings() {
            let combo = combo_of_binding(binding);
            let action = binding.action;
            let Some(def) = definitions().iter().find(|def| def.id == action.id()) else {
                continue;
            };
            let slot = def.keys.iter().position(|key| key.as_ref() == Some(&combo));
            let key = slot.and_then(|slot| map.keys(def.id)[slot].as_ref());
            if def.locked || key == Some(&combo) {
                registry.register(binding.clone());
            } else if let Some(key) = key {
                registry.register_with_key(binding, action, key);
            }
        }
        for def in definitions().iter().filter(|def| !def.locked) {
            let Some(action) = AppAction::from_id(def.id) else {
                continue;
            };
            let added = (0..SLOTS).filter(|&slot| def.keys[slot].is_none());
            for key in added.filter_map(|slot| map.keys(def.id)[slot].as_ref()) {
                // Dodatkowy klawisz działa jak pierwszy wzorcowy. Akcja bez wzorcowego klawisza
                // ma zasady podobnej: makro 7 jak makro 8, a zmiana anteny jak skok do stacji.
                let pattern = match action {
                    _ if def.keys[0].is_some() => action,
                    AppAction::ToggleTxState
                    | AppAction::HaltDigitalTx
                    | AppAction::FinishDigitalTx
                    | AppAction::CallQueued
                    | AppAction::CallNextQueued
                    | AppAction::FetchFromFldigi => AppAction::NextNeededSpot,
                    _ => AppAction::ContestMacro(7),
                };
                let first = standard
                    .bindings()
                    .iter()
                    .find(|b| b.action == pattern)
                    .map(|b| b.shortcut);
                for binding in standard.bindings() {
                    if binding.action == pattern && Some(binding.shortcut) == first {
                        registry.register_with_key(binding, action, key);
                    }
                }
            }
        }
        registry
    }

    fn register_with_key(&mut self, pattern: &ShortcutBinding, action: AppAction, key: &KeyCombo) {
        let Some(shortcut) = shortcut_of(key) else {
            return;
        };
        let mut binding = ShortcutBinding {
            action,
            shortcut,
            label: Cow::Owned(key.to_string()),
            ..pattern.clone()
        };
        // Zatrzymanie nadawania działa także podczas pisania i przy otwartym oknie.
        if matches!(
            action,
            AppAction::HaltDigitalTx | AppAction::FinishDigitalTx
        ) {
            binding.conflict_policy = ConflictPolicy::AllowInTextEditing;
            binding.modal_policy = ModalPolicy::Allow;
        }
        self.register(binding);
    }

    /// Bieżący skrót akcji albo „brak skrótu”.
    #[must_use]
    pub fn key_text(&self, action: AppAction, lang: Language) -> String {
        self.label_for_action(action)
            .unwrap_or_else(|| tr(key::KEYS_NONE, lang))
            .to_string()
    }

    /// Czy akcja ma ten klawisz bez modyfikatorów.
    #[must_use]
    pub fn has_key(&self, action: AppAction, key: Key) -> bool {
        let shortcut = KeyboardShortcut::new(Modifiers::NONE, key);
        self.bindings()
            .iter()
            .any(|b| b.enabled && b.action == action && b.shortcut == shortcut)
    }
}
