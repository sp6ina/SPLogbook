// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Skróty operatora w programie (`v1.6.0` #2, `2B`): okno, ustawienia, nadawanie i Mini HUD.

use super::change_history::{start, text};
use super::*;
use crate::core::i18n::{Language, key};
use crate::core::shortcuts::{KeyCombo, Keymap, ShortcutPrefs, n1mm_prefs};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::app_shortcuts::{action_name, load_shortcuts};
use crate::gui::shortcut_map::{combo_of, definitions, shortcut_of};
use crate::gui::shortcuts::{AppAction, ShortcutContext, ShortcutRegistry};
use crate::gui::state::shortcuts::Capture;
use egui::{Key, Modifiers};
use std::collections::BTreeSet;

const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

fn prefs(changes: &[(&str, &[&str])]) -> ShortcutPrefs {
    let changes = changes.iter().map(|(id, keys)| {
        let keys = keys.iter().map(|key| (*key).to_string()).collect();
        ((*id).to_string(), keys)
    });
    ShortcutPrefs {
        changes: changes.collect(),
        transmit_confirmed: BTreeSet::new(),
    }
}

/// Akcja, którą daje klawisz przy otwartych bramkach.
fn resolved(
    registry: &ShortcutRegistry,
    context: ShortcutContext,
    key: Key,
    modifiers: Modifiers,
) -> Option<AppAction> {
    let ctx = egui::Context::default();
    let mut found = None;
    let input = egui::RawInput {
        events: s17g_key_tap(key, modifiers),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        found = found.or(registry.resolve(ui.ctx(), context, &s17a_open_gates()));
    });
    output.textures_delta.clear();
    found
}

/// Klatka z obsługą skrótów i oknem ich zmiany.
fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) -> A11yTree {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1300.0, 1000.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::shortcuts_window::render_shortcuts_window(app, ui.ctx());
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

fn press(ctx: &egui::Context, app: &mut SpLogApp, key: Key, modifiers: Modifiers) {
    let _ = frame(ctx, app, s17g_key_tap(key, modifiers));
    let _ = frame(ctx, app, Vec::new());
}

fn editor_open() -> (tempfile::TempDir, egui::Context, SpLogApp) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.open_shortcut_editor();
    let _ = frame(&ctx, &mut app, Vec::new());
    (dir, ctx, app)
}

/// Naciśnięcie klawisza w wybranym miejscu akcji.
fn assign(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    action: AppAction,
    slot: usize,
    key: (Key, Modifiers),
) {
    app.gui.shortcuts.editor.as_mut().unwrap().capture = Some(Capture::Slot(action.id(), slot));
    press(ctx, app, key.0, key.1);
}

#[test]
fn v160_2b_the_standard_keymap_is_the_standard_registry() {
    let standard = ShortcutRegistry::standard();
    let built = ShortcutRegistry::from_keymap(&Keymap::standard(definitions()));
    assert_eq!(built.bindings(), standard.bindings());
    for binding in standard.bindings() {
        let shortcut = binding.shortcut;
        let combo = combo_of(shortcut.logical_key, shortcut.modifiers);
        assert_eq!(combo.to_string(), binding.label, "one source of labels");
        assert_eq!(shortcut_of(&combo), Some(shortcut));
        assert_eq!(KeyCombo::parse(&binding.label), Some(combo));
        assert_eq!(
            AppAction::from_id(binding.action.id()),
            Some(binding.action)
        );
    }
    let ids: BTreeSet<&str> = AppAction::ALL.iter().map(|action| action.id()).collect();
    assert_eq!(ids.len(), AppAction::ALL.len(), "ids are unique");
}

/// Kryterium Bramki `#2`: skrótu PTT nie da się przypisać, osłabić ani przejąć w ustawieniach.
#[test]
fn v160_2b_edited_settings_cannot_touch_ptt() {
    let standard: Vec<_> = ptt_bindings(ShortcutRegistry::standard());
    for changes in [
        prefs(&[("ptt_on", &["F9"]), ("ptt_off", &[])]),
        prefs(&[("save_qso", &["Ctrl+F7"])]),
        prefs(&[("save_qso", &["Ctrl+Shift+F7", "F7"])]),
        prefs(&[("undo", &["Ctrl+Alt+F7"]), ("quit", &["Shift+F7"])]),
        prefs(&[("contest_macro_7", &["F7"])]),
    ] {
        let mut changes = changes;
        changes.transmit_confirmed = changes.changes.keys().cloned().collect();
        let state = load_shortcuts(&changes);
        assert!(!state.rejected.is_empty(), "{changes:?}");
        assert_eq!(ptt_bindings(&state.registry), standard);
        for context in [ShortcutContext::Global, ShortcutContext::ContestQsoEntry] {
            for (modifiers, expected) in [
                (CTRL_SHIFT, Some(AppAction::PttOn)),
                (Modifiers::COMMAND, Some(AppAction::PttOff)),
                (Modifiers::NONE, None),
                (Modifiers::SHIFT, None),
                (Modifiers::COMMAND | Modifiers::ALT, None),
            ] {
                let action = resolved(&state.registry, context, Key::F7, modifiers);
                assert_eq!(action, expected, "{changes:?} {modifiers:?}");
            }
        }
    }
}

fn ptt_bindings(registry: &ShortcutRegistry) -> Vec<crate::gui::shortcuts::ShortcutBinding> {
    let ptt = |action| matches!(action, AppAction::PttOn | AppAction::PttOff);
    let bindings = registry.bindings().iter();
    bindings.filter(|b| ptt(b.action)).cloned().collect()
}

/// To samo przez okno i przez plik.
#[test]
fn v160_2b_the_window_and_a_file_cannot_touch_ptt() {
    let (dir, ctx, mut app) = editor_open();
    app.config.cat_enabled = true;
    for modifiers in [Modifiers::NONE, Modifiers::COMMAND, CTRL_SHIFT] {
        assign(&ctx, &mut app, AppAction::SaveQso, 0, (Key::F7, modifiers));
        let editor = app.gui.shortcuts.editor.as_ref().unwrap();
        assert_eq!(editor.message.as_deref(), Some(text(key::KEYS_ISSUE_PTT)));
        assert!(editor.pending.is_none());
    }
    assign(
        &ctx,
        &mut app,
        AppAction::PttOn,
        0,
        (Key::F9, Modifiers::NONE),
    );
    assert_eq!(app.gui.shortcuts.keymap, Keymap::standard(definitions()));
    assert_eq!(
        app.ptt.last_outcome, None,
        "capturing a key never transmits"
    );

    let path = dir.path().join("keys.json");
    let file = r#"{"format":"splogbook-shortcuts","version":1,"changes":
        {"ptt_on":["F9"],"save_qso":["Ctrl+F7"],"filter":["Ctrl+U"]}}"#;
    std::fs::write(&path, file).unwrap();
    app.import_shortcuts(&path);
    let editor = app.gui.shortcuts.editor.as_ref().unwrap();
    let preview = editor.preview.clone().unwrap();
    assert_eq!(preview.rejected.len(), 2);
    app.accept_keymap(preview.map, true);
    let registry = &app.gui.shortcuts.registry;
    assert_eq!(
        ptt_bindings(registry),
        ptt_bindings(ShortcutRegistry::standard())
    );
    assert_eq!(registry.label_for_action(AppAction::SaveQso), Some("F2"));
    assert_eq!(
        registry.label_for_action(AppAction::FocusFilter),
        Some("Ctrl+U")
    );
}

/// Zmiana działa od razu, zostaje po ponownym starcie, a wzór wraca.
#[test]
fn v160_2b_a_changed_shortcut_works_and_is_stored() {
    let (dir, ctx, mut app) = editor_open();
    assign(
        &ctx,
        &mut app,
        AppAction::ToggleCluster,
        0,
        (Key::U, CTRL_SHIFT),
    );
    assert_eq!(app.shortcut_label(AppAction::ToggleCluster), "Ctrl+Shift+U");
    let registry = app.gui.shortcuts.registry.clone();
    let global = ShortcutContext::Global;
    assert_eq!(
        resolved(&registry, global, Key::U, CTRL_SHIFT),
        Some(AppAction::ToggleCluster)
    );
    assert_eq!(
        resolved(&registry, global, Key::D, Modifiers::COMMAND),
        None
    );
    let stored =
        crate::core::station::AppConfig::load_without_secrets(&app.paths.config_file_path).unwrap();
    assert_eq!(
        stored.shortcuts,
        prefs(&[("cluster", &["Ctrl+Shift+U"])]),
        "only the difference is stored"
    );
    drop(app);
    let app = start(dir.path());
    assert_eq!(app.shortcut_label(AppAction::ToggleCluster), "Ctrl+D");
    let state = load_shortcuts(&stored.shortcuts);
    assert_eq!(state.registry.bindings(), registry.bindings());
}

/// Skrót z dodatkowym `Shift` nie jest przejmowany przez ważniejszy bez niego.
#[test]
fn v160_2b_the_exact_combination_wins() {
    let state = load_shortcuts(&prefs(&[("cluster", &["Ctrl+Shift+N"])]));
    assert_eq!(state.rejected, []);
    let global = ShortcutContext::Global;
    assert_eq!(
        resolved(&state.registry, global, Key::N, CTRL_SHIFT),
        Some(AppAction::ToggleCluster)
    );
    assert_eq!(
        resolved(&state.registry, global, Key::N, Modifiers::COMMAND),
        Some(AppAction::NewQso)
    );
}

#[test]
fn v160_2b_a_conflict_is_shown_before_saving() {
    let (_dir, ctx, mut app) = editor_open();
    assign(
        &ctx,
        &mut app,
        AppAction::ToggleCluster,
        0,
        (Key::B, Modifiers::COMMAND),
    );
    assert_eq!(app.shortcut_label(AppAction::ToggleCluster), "Ctrl+D");
    let tree = frame(&ctx, &mut app, Vec::new());
    let texts = tree.label_texts();
    let bandmap = action_name(AppAction::ToggleBandmap, Language::En);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Ctrl+B") && t.contains(&bandmap)),
        "{texts:?}"
    );
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
    let pending = app.gui.shortcuts.editor.as_ref().unwrap().pending.clone();
    let swapped = pending.unwrap().proposal.swapped.unwrap();
    app.accept_keymap(swapped, false);
    assert_eq!(app.shortcut_label(AppAction::ToggleCluster), "Ctrl+B");
    assert_eq!(app.shortcut_label(AppAction::ToggleBandmap), "Ctrl+D");
    // `Esc` zamyka najpierw pytanie, potem okno.
    assign(
        &ctx,
        &mut app,
        AppAction::OpenStats,
        0,
        (Key::F1, Modifiers::NONE),
    );
    assert!(app.gui.shortcuts.editor.as_ref().unwrap().pending.is_some());
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert!(app.gui.shortcuts.editor.as_ref().unwrap().pending.is_none());
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert!(app.gui.shortcuts.editor.is_none());
}

/// Podczas nadawania okno skrótów nie zabiera klawiszy.
#[test]
fn v160_2b_capture_never_holds_keys_while_transmitting() {
    let (_dir, ctx, mut app) = editor_open();
    app.cat.connected = true;
    app.cat.rig_state.ptt = true;
    let slot = (Key::F9, Modifiers::NONE);
    assign(&ctx, &mut app, AppAction::ToggleCluster, 0, slot);
    assert_eq!(app.shortcut_label(AppAction::ToggleCluster), "Ctrl+D");
    let editor = app.gui.shortcuts.editor.as_ref().unwrap();
    assert!(editor.capture.is_none());
}

/// Wyłączony skrót nie działa też z pola znaku.
#[tokio::test]
async fn v160_2b_a_disabled_shortcut_does_not_work_in_the_callsign_field() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ctx = egui::Context::default();
    let enter = |app: &mut SpLogApp, events| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            app.handle_input_and_shortcuts(ui.ctx());
            let field = egui::TextEdit::singleline(&mut app.entry.callsign)
                .id(egui::Id::new("qso_entry_callsign"));
            let field = ui.add(field);
            field.request_focus();
            app.render_entry_preview(ui, &field);
        });
        output.textures_delta.clear();
    };
    for (keys, expected) in [(None, ""), (Some(&[][..]), "NOSPLIT")] {
        let changes = keys.map(|keys| prefs(&[("entry_split", keys)]));
        app.apply_keymap(load_shortcuts(&changes.unwrap_or_default()).keymap);
        app.entry.callsign = "NOSPLIT".into();
        enter(&mut app, Vec::new());
        enter(&mut app, s17g_key_tap(Key::Enter, Modifiers::COMMAND));
        assert_eq!(app.entry.callsign, expected, "{keys:?}");
    }
}

/// Klawisz nadający: bez zgody nic się nie zmienia, a blokady makra zostają takie same.
#[test]
fn v160_2b_a_transmitting_key_waits_for_consent() {
    let (_dir, ctx, mut app) = editor_open();
    let action = AppAction::ContestMacro(6);
    assert_eq!(app.shortcut_label(action), "", "F7 belongs to PTT");
    assign(&ctx, &mut app, action, 0, (Key::F9, Modifiers::NONE));
    let pending = app.gui.shortcuts.editor.as_ref().unwrap().pending.clone();
    let map = pending.unwrap().proposal.taken.unwrap();
    app.accept_keymap(map.clone(), false);
    assert_eq!(app.shortcut_label(action), "");
    app.accept_keymap(map, true);
    assert_eq!(app.shortcut_label(action), "F9");
    let registry = app.gui.shortcuts.registry.clone();
    let of = |registry: &ShortcutRegistry, action| {
        let mut bindings = registry.bindings().iter();
        bindings.find(|b| b.action == action).cloned().unwrap()
    };
    let (new, pattern) = (
        of(&registry, action),
        of(&registry, AppAction::ContestMacro(7)),
    );
    assert_eq!(new.modal_policy, pattern.modal_policy);
    assert_eq!(new.context, pattern.context);
    assert_eq!(
        resolved(&registry, ShortcutContext::Global, Key::F9, Modifiers::NONE),
        None
    );
}

/// Zestaw „jak N1MM+” wchodzi w całości i bez konfliktów, także w edycji ostatniego QSO.
#[test]
fn v160_2b_the_n1mm_set_has_no_conflicts() {
    let state = load_shortcuts(&n1mm_prefs());
    assert_eq!(state.rejected, []);
    let entry = ShortcutContext::ContestQsoEntry;
    for (key, action) in [
        (Key::Y, AppAction::EditLastQso),
        (Key::P, AppAction::SendSpot),
        (Key::L, AppAction::FocusLog),
        (Key::W, AppAction::ContestWipeQso),
        (Key::F, AppAction::FocusFilter),
    ] {
        let found = resolved(&state.registry, entry, key, Modifiers::COMMAND);
        assert_eq!(found, Some(action), "{key:?}");
    }
    let keymap = Keymap::standard(definitions());
    let transmits = keymap.transmit_changes(definitions(), &state.keymap);
    assert_eq!(transmits, [] as [&str; 0]);
}

/// `4.2`: Mini HUD ma te same skróty oprócz nadawania, a naciśnięcie działa raz.
#[test]
fn v160_2b_the_hud_window_uses_the_same_shortcuts_without_transmitting() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.apply_keymap(load_shortcuts(&prefs(&[("open_stats", &["Ctrl+U"])])).keymap);
    let ctx = egui::Context::default();
    let hud = |app: &mut SpLogApp, key, modifiers| {
        let input = egui::RawInput {
            events: s17g_key_tap(key, modifiers),
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            app.handle_hud_shortcuts(ui.ctx());
            app.handle_hud_shortcuts(ui.ctx());
        });
        output.textures_delta.clear();
    };
    let fullscreen = app.gui.appearance.is_fullscreen;
    hud(&mut app, Key::F11, Modifiers::NONE);
    assert_ne!(app.gui.appearance.is_fullscreen, fullscreen, "handled once");
    hud(&mut app, Key::U, Modifiers::COMMAND);
    assert!(app.views.panel(crate::gui::state::Tile::Statistics).visible);

    app.config.cat_enabled = true;
    hud(&mut app, Key::F7, CTRL_SHIFT);
    hud(&mut app, Key::F7, Modifiers::COMMAND);
    hud(&mut app, Key::F8, Modifiers::NONE);
    assert_eq!(app.ptt.last_outcome, None, "PTT is not even requested");
    assert!(!app.voice_keyer.show_window, "the voice keyer stays closed");
}

/// Podręcznik i podpowiedzi pokazują bieżące skróty we wszystkich językach.
#[test]
fn v160_2b_every_text_shows_the_current_shortcut() {
    use crate::core::i18n::manual;
    let mut expected: Option<BTreeSet<String>> = None;
    for lang in Language::ALL {
        let mut ids = BTreeSet::new();
        for section in manual(lang) {
            for part in section.body.split("{key:").skip(1) {
                let id = part.split_once('}').unwrap().0;
                assert!(AppAction::from_id(id).is_some(), "{lang:?}: {id}");
                ids.insert(id.to_string());
            }
        }
        assert!(ids.len() > 25, "{lang:?}");
        assert_eq!(
            expected.get_or_insert_with(|| ids.clone()),
            &ids,
            "{lang:?}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let hint = app.with_shortcut(key::SUGGEST_SHORTCUT, AppAction::BestSuggestion);
    assert!(hint.contains("Ctrl+G"), "{hint}");
    app.apply_keymap(load_shortcuts(&prefs(&[("best_suggestion", &["Ctrl+U"])])).keymap);
    let hint = app.with_shortcut(key::SUGGEST_SHORTCUT, AppAction::BestSuggestion);
    assert!(hint.contains("Ctrl+U"), "{hint}");
}
