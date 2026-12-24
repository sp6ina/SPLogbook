// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Skróty operatora (`v1.6.0` #2, `2B`): wczytanie i zapis zmian, przechwycenie klawisza dla
//! okna skrótów, plik wymiany oraz skróty w osobnym oknie Mini HUD.

use super::*;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::shortcuts::{
    KeyCombo, KeyIssue, Keymap, Keys, RejectReason, Rejected, ShortcutPrefs, read_file, write_file,
};
use crate::gui::ptt_input::PttImeTracker;
use crate::gui::shortcut_map::{combo_of, definitions};
use crate::gui::shortcuts::{AppAction, ShortcutGates, ShortcutRegistry};
use crate::gui::state::shortcuts::{
    Capture, KeysPreview, PendingKeys, ShortcutEditor, ShortcutsState,
};
use std::path::Path;

/// Nazwa akcji w bieżącym języku.
#[must_use]
pub(crate) fn action_name(action: AppAction, lang: Language) -> String {
    if let AppAction::ContestMacro(index) = action {
        return Msg::new(key::KEYS_CONTEST_MACRO)
            .arg("number", index + 1)
            .text(lang);
    }
    tr(super::app_chrome::shortcut_description_key(action), lang).to_string()
}

fn name_of_id(id: &str, lang: Language) -> String {
    AppAction::from_id(id).map_or_else(|| id.to_string(), |action| action_name(action, lang))
}

pub(crate) fn issue_text(issue: KeyIssue, lang: Language) -> &'static str {
    let text = match issue {
        KeyIssue::Ptt => key::KEYS_ISSUE_PTT,
        KeyIssue::Reserved => key::KEYS_ISSUE_RESERVED,
        KeyIssue::TypesText => key::KEYS_ISSUE_TEXT,
        KeyIssue::Unknown => key::KEYS_ISSUE_UNKNOWN,
    };
    tr(text, lang)
}

/// Pominięty wpis: akcja, klawisz i powód.
#[must_use]
pub(crate) fn rejected_text(entry: &Rejected, lang: Language) -> String {
    let reason = match entry.reason {
        RejectReason::UnknownAction => tr(key::KEYS_REASON_ACTION, lang).to_string(),
        RejectReason::Locked => tr(key::KEYS_LOCKED, lang).to_string(),
        RejectReason::Key(issue) => issue_text(issue, lang).to_string(),
        RejectReason::TooMany => tr(key::KEYS_REASON_TOO_MANY, lang).to_string(),
        RejectReason::Conflict(other) => Msg::new(key::KEYS_REASON_CONFLICT)
            .arg("action", name_of_id(other, lang))
            .text(lang),
        RejectReason::NotConfirmed => tr(key::KEYS_REASON_CONSENT, lang).to_string(),
    };
    let action = name_of_id(&entry.action, lang);
    format!("{action} [{}]: {reason}", entry.key)
}

/// Skróty z ustawień; złe wpisy są pominięte.
#[must_use]
pub(crate) fn load_shortcuts(prefs: &ShortcutPrefs) -> ShortcutsState {
    let (keymap, rejected) = Keymap::load(definitions(), prefs);
    ShortcutsState {
        registry: Arc::new(ShortcutRegistry::from_keymap(&keymap)),
        keymap,
        rejected,
        editor: None,
    }
}

impl SpLogApp {
    /// Bieżący skrót akcji; pusty tekst, gdy jest wyłączony.
    #[must_use]
    pub(crate) fn shortcut_label(&self, action: AppAction) -> String {
        let registry = &self.gui.shortcuts.registry;
        registry
            .label_for_action(action)
            .unwrap_or_default()
            .to_string()
    }

    /// Tekst z bieżącym skrótem w miejscu `{key}`.
    #[must_use]
    pub(crate) fn with_shortcut(&self, text: crate::core::i18n::Key, action: AppAction) -> String {
        let lang = self.lang();
        let label = self.gui.shortcuts.registry.key_text(action, lang);
        Msg::new(text).arg("key", label).text(lang)
    }

    pub(crate) fn open_shortcut_editor(&mut self) {
        self.gui.shortcuts.editor = Some(ShortcutEditor {
            focus: true,
            ..ShortcutEditor::default()
        });
    }

    /// Wprowadza nowe klawisze i zapisuje w ustawieniach różnice od wzoru.
    pub(crate) fn apply_keymap(&mut self, map: Keymap) {
        self.config.shortcuts = map.prefs(definitions());
        let shortcuts = &mut self.gui.shortcuts;
        shortcuts.registry = Arc::new(ShortcutRegistry::from_keymap(&map));
        shortcuts.keymap = map;
        shortcuts.rejected.clear();
        self.save_station_config();
        self.note_in_editor(tr(key::KEYS_SAVED, self.lang()).to_string());
    }

    fn note_in_editor(&mut self, text: String) {
        if let Some(editor) = &mut self.gui.shortcuts.editor {
            editor.message = Some(text);
        }
    }

    /// Sprawdza nowe klawisze akcji. Bez konfliktu i bez nadawania zapisuje od razu, inaczej
    /// pokazuje pytanie.
    pub(crate) fn propose_keys(&mut self, action: &'static str, keys: Keys) {
        let map = &self.gui.shortcuts.keymap;
        let proposal = match map.propose(definitions(), action, keys.clone()) {
            Ok(proposal) => proposal,
            Err(issue) => {
                self.note_in_editor(issue_text(issue, self.lang()).to_string());
                return;
            }
        };
        let harmless = |new: &Keymap| map.transmit_changes(definitions(), new).is_empty();
        if proposal.conflicts.is_empty()
            && let Some(new) = proposal.taken.as_ref().filter(|new| harmless(new))
        {
            let new = new.clone();
            self.apply_keymap(new);
        } else if let Some(editor) = &mut self.gui.shortcuts.editor {
            editor.pending = Some(PendingKeys {
                action,
                keys,
                proposal,
                consent: false,
            });
        }
    }

    /// Zapisuje przyjętą zmianę razem ze zgodą na klawisze, które nadają.
    pub(crate) fn accept_keymap(&mut self, mut map: Keymap, consent: bool) {
        let transmits = self
            .gui
            .shortcuts
            .keymap
            .transmit_changes(definitions(), &map);
        if !transmits.is_empty() && !consent {
            self.note_in_editor(tr(key::KEYS_REASON_CONSENT, self.lang()).to_string());
            return;
        }
        map.confirm_transmit(&transmits);
        self.apply_keymap(map);
        if let Some(editor) = &mut self.gui.shortcuts.editor {
            editor.pending = None;
            editor.preview = None;
        }
    }

    /// Podgląd całego zestawu przed zapisem: import, zestaw gotowy albo powrót do wzoru.
    pub(crate) fn preview_shortcuts(&mut self, prefs: &ShortcutPrefs) {
        let (map, rejected) = Keymap::load(definitions(), prefs);
        if let Some(editor) = &mut self.gui.shortcuts.editor {
            editor.pending = None;
            editor.message = None;
            editor.preview = Some(KeysPreview {
                map,
                rejected,
                consent: false,
            });
        }
    }

    pub(crate) fn import_shortcuts(&mut self, path: &Path) {
        match read_file(path) {
            Ok(prefs) => self.preview_shortcuts(&prefs),
            Err(e) => {
                let text = Msg::new(key::KEYS_FILE_ERROR).arg("err", e);
                self.note_in_editor(text.text(self.lang()));
            }
        }
    }

    pub(crate) fn export_shortcuts(&mut self, path: &Path) {
        let prefs = self.gui.shortcuts.keymap.prefs(definitions());
        let text = match write_file(path, &prefs) {
            Ok(()) => Msg::new(key::KEYS_EXPORTED).arg("path", path.display()),
            Err(e) => Msg::new(key::KEYS_FILE_ERROR).arg("err", e),
        };
        self.note_in_editor(text.text(self.lang()));
    }

    /// Gdy okno skrótów czeka na klawisz, bierze go w całości: żaden skrót, także PTT, wtedy
    /// nie działa. `Esc` przerywa. Podczas nadawania nie czeka, żeby nie odebrać klawisza
    /// kończącego nadawanie.
    pub(crate) fn capture_shortcut(&mut self, ctx: &egui::Context) -> bool {
        let transmitting = self.is_transmitting();
        let Some(editor) = &mut self.gui.shortcuts.editor else {
            return false;
        };
        let Some(capture) = editor.capture.filter(|_| !transmitting) else {
            editor.capture = None;
            return false;
        };
        let clipboard = |name: &str| KeyCombo {
            ctrl: true,
            alt: false,
            shift: false,
            key: name.to_string(),
        };
        let mut pressed: Option<KeyCombo> = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let combo = match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } => combo_of(*key, *modifiers),
                    egui::Event::Copy => clipboard("C"),
                    egui::Event::Cut => clipboard("X"),
                    egui::Event::Paste(_) => clipboard("V"),
                    egui::Event::Key { pressed: true, .. } | egui::Event::Text(_) => return false,
                    _ => return true,
                };
                pressed.get_or_insert(combo);
                false
            });
        });
        let Some(combo) = pressed else {
            return true;
        };
        editor.capture = None;
        if combo.key == "Esc" && !combo.ctrl && !combo.alt && !combo.shift {
            return true;
        }
        editor.message = None;
        match capture {
            Capture::Search => editor.search_key = Some(combo),
            Capture::Slot(action, slot) => {
                let mut keys = self.gui.shortcuts.keymap.keys(action).clone();
                keys[slot] = Some(combo);
                self.propose_keys(action, keys);
            }
        }
        true
    }

    /// Skróty w oknie Mini HUD „zawsze na wierzchu” (`4.2`). Ma ono własne zdarzenia klawiatury,
    /// więc jedno naciśnięcie działa tylko w jednym oknie. Bramki nadawania dotyczą głównego
    /// okna, dlatego PTT, makra CW i Voice Keyer tutaj nie działają.
    pub(crate) fn handle_hud_shortcuts(&mut self, ctx: &egui::Context) {
        let ime_id = egui::Id::new("hud_ime_tracker");
        let mut ime = ctx.data(|d| d.get_temp::<PttImeTracker>(ime_id).unwrap_or_default());
        let (window_focused, ime_composing) =
            ctx.input(|input| (input.focused, ime.observe_frame(&input.events)));
        ctx.data_mut(|d| d.insert_temp(ime_id, ime));
        let context = self
            .determine_active_focus_context(ctx)
            .to_shortcut_context();
        let gates = ShortcutGates {
            text_editing: ctx.egui_wants_keyboard_input() || ctx.text_edit_focused(),
            ime_composing,
            window_focused,
            modal_open: self.is_modal_context_open(ctx),
        };
        let registry = self.gui.shortcuts.registry.clone();
        let Some(action) = registry.resolve_if(ctx, context, &gates, |a| !a.transmits()) else {
            return;
        };
        self.run_action(ctx, action);
        // Okna programu otwierają się w głównym oknie.
        if self.is_modal_context_open(ctx) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
    }
}
