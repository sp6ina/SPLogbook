// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno zmiany skrótów (`v1.6.0` #2, `2B`): lista akcji, wyszukiwanie po nazwie i klawiszu,
//! konflikty, gotowy zestaw oraz plik wymiany z podglądem.

use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::shortcuts::{ActionDef, KeyConflict, Keymap, Keys, SLOTS, Scope, n1mm_prefs};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_shortcuts::{action_name, rejected_text};
use crate::gui::shortcut_map::definitions;
use crate::gui::shortcuts::{AppAction, HelpSection};
use crate::gui::state::shortcuts::{Capture, KeysPreview, PendingKeys, ShortcutEditor};
use crate::gui::theme::{Palette, ThemeExt};
use eframe::egui;
use egui::accesskit::Live;

const WINDOW_ID: &str = "shortcut_editor_window";

/// Co wybrano w tej klatce. Wykonanie jest po narysowaniu okna.
enum Command {
    Propose(&'static str, Keys),
    Accept(Keymap, bool),
    Cancel,
    Preview(crate::core::shortcuts::ShortcutPrefs),
    Import,
    Export,
}

fn scope_name(scope: Scope) -> Key {
    match scope {
        Scope::Global => key::KEYS_SCOPE_GLOBAL,
        Scope::Entry => key::KEYS_SCOPE_ENTRY,
        Scope::Contest => key::KEYS_SCOPE_CONTEST,
        Scope::Table => key::KEYS_SCOPE_TABLE,
        Scope::Dialog => key::KEYS_SCOPE_DIALOG,
    }
}

/// Nazwy miejsc, w których działa skrót.
fn scopes_text(scopes: &[Scope], lang: Language) -> String {
    let mut names: Vec<&str> = scopes.iter().map(|s| tr(scope_name(*s), lang)).collect();
    names.dedup();
    names.join(", ")
}

/// Klawisze akcji jako tekst, np. `F12 / Ctrl+H`.
fn keys_text(keys: &Keys, lang: Language) -> String {
    let keys: Vec<String> = keys.iter().flatten().map(ToString::to_string).collect();
    if keys.is_empty() {
        tr(key::KEYS_NONE, lang).to_string()
    } else {
        keys.join(" / ")
    }
}

fn definition(action: &str) -> Option<&'static ActionDef> {
    definitions().iter().find(|def| def.id == action)
}

pub fn render_shortcuts_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let shortcuts = &mut app.gui.shortcuts;
    let Some(editor) = &mut shortcuts.editor else {
        return;
    };
    let (map, rejected) = (&shortcuts.keymap, &shortcuts.rejected);
    let title = tr(key::KEYS_TITLE, lang);
    let mut open = true;
    let mut command = None;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([720.0, 560.0])
        .min_size([420.0, 300.0])
        .collapsible(false)
        .show(ctx, |ui| {
            let palette = ui.palette();
            render_tools(ui, editor, lang, &mut command);
            if !rejected.is_empty() {
                ui.colored_label(palette.warning, tr(key::KEYS_REJECTED, lang));
                for entry in rejected {
                    ui.label(rejected_text(entry, lang));
                }
            }
            if let Some(capture) = editor.capture {
                let what = match capture {
                    Capture::Search => tr(key::KEYS_SEARCH_KEY, lang).to_string(),
                    Capture::Slot(action, _) => AppAction::from_id(action)
                        .map_or_else(String::new, |a| action_name(a, lang)),
                };
                let text = format!("{what}: {}", tr(key::KEYS_PRESS, lang));
                let label = ui.strong(&text);
                a11y::live_text(&label, Live::Assertive, &text);
            } else if let Some(message) = &editor.message {
                let label = ui.strong(message);
                a11y::live_text(&label, Live::Polite, message);
            }
            if let Some(pending) = &mut editor.pending {
                render_pending(ui, map, pending, &palette, lang, &mut command);
            } else if let Some(preview) = &mut editor.preview {
                render_preview(ui, map, preview, &palette, lang, &mut command);
            }
            ui.separator();
            render_actions(ui, map, editor, &palette, lang, &mut command);
            ui.separator();
            ui.label(egui::RichText::new(tr(key::KEYS_HUD_NOTE, lang)).color(palette.text_muted));
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    match command {
        Some(Command::Propose(action, keys)) => app.propose_keys(action, keys),
        Some(Command::Accept(map, consent)) => app.accept_keymap(map, consent),
        Some(Command::Preview(prefs)) => app.preview_shortcuts(&prefs),
        Some(Command::Cancel) => {
            editor_of(app, |editor| {
                editor.pending = None;
                editor.preview = None;
            });
        }
        Some(Command::Import) => {
            let picked = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file();
            if let Some(path) = picked {
                app.import_shortcuts(&path);
            }
        }
        Some(Command::Export) => {
            let picked = rfd::FileDialog::new()
                .set_file_name("splogbook_shortcuts.json")
                .add_filter("JSON", &["json"])
                .save_file();
            if let Some(path) = picked {
                app.export_shortcuts(&path);
            }
        }
        None => {}
    }
    if !open {
        app.gui.shortcuts.editor = None;
    }
}

fn editor_of(app: &mut SpLogApp, change: impl FnOnce(&mut ShortcutEditor)) {
    if let Some(editor) = &mut app.gui.shortcuts.editor {
        change(editor);
    }
}

fn render_tools(
    ui: &mut egui::Ui,
    editor: &mut ShortcutEditor,
    lang: Language,
    command: &mut Option<Command>,
) {
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(tr(key::BTN_SEARCH, lang));
        let field = egui::TextEdit::singleline(&mut editor.search).desired_width(180.0);
        let field = a11y::labelled(ui.add(field), &label);
        if std::mem::take(&mut editor.focus) {
            field.request_focus();
        }
        if ui.button(tr(key::KEYS_SEARCH_KEY, lang)).clicked() {
            editor.capture = Some(Capture::Search);
        }
        if let Some(combo) = &editor.search_key {
            ui.monospace(combo.to_string());
            if a11y::named(ui.button("✕"), tr(key::BTN_CLEAR, lang)).clicked() {
                editor.search_key = None;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (text, chosen) in [
            (key::KEYS_N1MM, Command::Preview(n1mm_prefs())),
            (key::KEYS_IMPORT, Command::Import),
            (key::KEYS_EXPORT, Command::Export),
            (
                key::KEYS_RESTORE_ALL,
                Command::Preview(crate::core::shortcuts::ShortcutPrefs::default()),
            ),
        ] {
            if ui.button(tr(text, lang)).clicked() {
                *command = Some(chosen);
            }
        }
    });
}

/// Pytanie o klawisz, który ma już inna akcja, albo o klawisz, który nadaje.
fn render_pending(
    ui: &mut egui::Ui,
    map: &Keymap,
    pending: &mut PendingKeys,
    palette: &Palette,
    lang: Language,
    command: &mut Option<Command>,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        let name = AppAction::from_id(pending.action)
            .map_or_else(String::new, |action| action_name(action, lang));
        ui.strong(format!("{name}: {}", keys_text(&pending.keys, lang)));
        for conflict in &pending.proposal.conflicts {
            ui.colored_label(palette.warning, conflict_text(conflict, lang));
        }
        let proposal = &pending.proposal;
        let maps = [proposal.taken.as_ref(), proposal.swapped.as_ref()];
        let transmits = maps
            .into_iter()
            .flatten()
            .any(|new| !map.transmit_changes(definitions(), new).is_empty());
        if transmits {
            ui.checkbox(&mut pending.consent, tr(key::KEYS_CONSENT, lang));
        }
        ui.horizontal(|ui| {
            let take = if proposal.conflicts.is_empty() {
                key::KEYS_APPLY
            } else {
                key::KEYS_TAKE
            };
            for (text, new) in [(key::KEYS_SWAP, &proposal.swapped), (take, &proposal.taken)] {
                let Some(new) = new else { continue };
                let allowed =
                    pending.consent || map.transmit_changes(definitions(), new).is_empty();
                let button = egui::Button::new(tr(text, lang));
                if ui.add_enabled(allowed, button).clicked() {
                    *command = Some(Command::Accept(new.clone(), pending.consent));
                }
            }
            if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                *command = Some(Command::Cancel);
            }
        });
    });
}

fn conflict_text(conflict: &KeyConflict, lang: Language) -> String {
    let name = AppAction::from_id(conflict.action)
        .map_or_else(String::new, |action| action_name(action, lang));
    Msg::new(key::KEYS_CONFLICT)
        .arg("key", &conflict.combo)
        .arg("action", name)
        .arg("where", scopes_text(&conflict.scopes, lang))
        .text(lang)
}

/// Różnice zestawu przed zapisem.
fn render_preview(
    ui: &mut egui::Ui,
    map: &Keymap,
    preview: &mut KeysPreview,
    palette: &Palette,
    lang: Language,
    command: &mut Option<Command>,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(tr(key::KEYS_PREVIEW, lang));
        let differences = map.differences(&preview.map);
        if differences.is_empty() {
            ui.label(tr(key::KEYS_PREVIEW_SAME, lang));
        }
        egui::ScrollArea::vertical()
            .id_salt("shortcut_preview")
            .max_height(180.0)
            .show(ui, |ui| {
                for (action, before, after) in &differences {
                    let name = AppAction::from_id(action)
                        .map_or_else(String::new, |action| action_name(action, lang));
                    let before = keys_text(before, lang);
                    ui.label(format!("{name}: {before} → {}", keys_text(after, lang)));
                }
                if !preview.rejected.is_empty() {
                    ui.colored_label(palette.warning, tr(key::KEYS_REJECTED, lang));
                }
                for entry in &preview.rejected {
                    ui.label(rejected_text(entry, lang));
                }
            });
        let transmits = map.transmit_changes(definitions(), &preview.map);
        if !transmits.is_empty() {
            ui.checkbox(&mut preview.consent, tr(key::KEYS_CONSENT, lang));
        }
        ui.horizontal(|ui| {
            let ready = !differences.is_empty() && (transmits.is_empty() || preview.consent);
            let button = egui::Button::new(tr(key::KEYS_APPLY, lang));
            if ui.add_enabled(ready, button).clicked() {
                *command = Some(Command::Accept(preview.map.clone(), preview.consent));
            }
            if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                *command = Some(Command::Cancel);
            }
        });
    });
}

/// Czy akcja pasuje do wyszukiwania po nazwie i po klawiszu.
fn matches(editor: &ShortcutEditor, map: &Keymap, def: &ActionDef, name: &str) -> bool {
    let wanted = editor.search.trim().to_lowercase();
    let keys = map.keys(def.id);
    let by_key = |combo| keys.iter().flatten().any(|key| key == combo);
    (wanted.is_empty() || name.to_lowercase().contains(&wanted))
        && editor.search_key.as_ref().is_none_or(by_key)
}

fn render_actions(
    ui: &mut egui::Ui,
    map: &Keymap,
    editor: &mut ShortcutEditor,
    palette: &Palette,
    lang: Language,
    command: &mut Option<Command>,
) {
    let height = (ui.available_height() - 48.0).max(140.0);
    egui::ScrollArea::vertical()
        .id_salt("shortcut_actions")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut found = false;
            for section in HelpSection::ALL {
                let rows: Vec<(AppAction, &ActionDef, String)> = AppAction::ALL
                    .into_iter()
                    .filter(|action| action.help_section() == section)
                    .filter_map(|action| {
                        let def = definition(action.id())?;
                        let name = action_name(action, lang);
                        matches(editor, map, def, &name).then_some((action, def, name))
                    })
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                found = true;
                let title = tr(
                    crate::gui::app::app_chrome::shortcut_section_key(section),
                    lang,
                );
                ui.heading(egui::RichText::new(title).size(14.0).color(palette.accent));
                egui::Grid::new(("shortcut_rows", section))
                    .num_columns(5)
                    .striped(true)
                    .show(ui, |ui| {
                        for (action, def, name) in &rows {
                            render_action(ui, map, editor, *action, def, name, lang, command);
                            ui.end_row();
                        }
                    });
            }
            if !found {
                ui.label(tr(key::PALETTE_NO_RESULTS, lang));
            }
        });
}

#[expect(clippy::too_many_arguments, reason = "one row of the list")]
fn render_action(
    ui: &mut egui::Ui,
    map: &Keymap,
    editor: &mut ShortcutEditor,
    action: AppAction,
    def: &ActionDef,
    name: &str,
    lang: Language,
    command: &mut Option<Command>,
) {
    ui.horizontal(|ui| {
        ui.label(name);
        if action.transmits() {
            ui.label(format!("📡 {}", tr(key::KEYS_TRANSMITS, lang)));
        }
    });
    let keys = map.keys(def.id);
    if def.locked {
        ui.monospace(keys_text(keys, lang));
        ui.label(tr(key::KEYS_LOCKED, lang));
        return;
    }
    for slot in 0..SLOTS {
        ui.horizontal(|ui| {
            let shown = keys[slot].as_ref().map(ToString::to_string);
            let text = shown.unwrap_or_else(|| tr(key::KEYS_NONE, lang).to_string());
            let scopes = scopes_text(&def.scopes[slot], lang);
            let what = tr([key::KEYS_FIRST, key::KEYS_SECOND][slot], lang);
            let button = a11y::named_with(ui.button(&text), || format!("{name}, {what}: {text}"));
            if button.on_hover_text(scopes).clicked() {
                editor.capture = Some(Capture::Slot(def.id, slot));
                editor.pending = None;
                editor.preview = None;
            }
            if keys[slot].is_some() {
                let turn_off = tr(key::KEYS_TURN_OFF, lang);
                let button = a11y::named_with(ui.small_button("✕"), || {
                    format!("{turn_off}: {name}, {text}")
                });
                if button.on_hover_text(turn_off).clicked() {
                    let mut keys = keys.clone();
                    keys[slot] = None;
                    *command = Some(Command::Propose(def.id, keys));
                }
            }
        });
    }
    if keys != &def.keys {
        let restore = tr(key::KEYS_RESTORE, lang);
        let button = a11y::named_with(ui.button("↺"), || format!("{restore}: {name}"));
        if button.on_hover_text(restore).clicked() {
            *command = Some(Command::Propose(def.id, def.keys.clone()));
        }
    }
}
