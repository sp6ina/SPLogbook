// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zestawy CAT i CW w oknie profili, wskazania profilu i pytanie przed przełączeniem
//! (`v1.6.0` #2, `2B`).

use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::profile_links::{
    MAX_SET_NAME_CHARS, RenameError, SetChange, SetKind, delete_set, rename_set, set_names,
};
use crate::core::station::{AppConfig, WorkspaceProfile};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_profiles::ProfileAnswer;
use crate::gui::state::profiles::{ProfileQuestion, SetRename};
use crate::gui::theme::ThemeExt;
use eframe::egui;

const QUESTION_ID: &str = "profile_switch_question";

fn named(message: Key, name: &str, lang: Language) -> String {
    Msg::new(message).arg("name", name).text(lang)
}

/// Lista zestawów jednego rodzaju: zapis bieżących ustawień, zmiana nazwy, usunięcie.
pub(crate) fn render_sets(app: &mut SpLogApp, ui: &mut egui::Ui, kind: SetKind) {
    let lang = app.gui.appearance.language;
    let title = match kind {
        SetKind::Cat => key::WS_LINKS_CAT_SETS,
        SetKind::Cw => key::WS_LINKS_CW_SETS,
    };
    egui::CollapsingHeader::new(tr(title, lang))
        .id_salt(title.as_str())
        .show(ui, |ui| {
            let draft = match kind {
                SetKind::Cat => &mut app.gui.profiles.new_cat,
                SetKind::Cw => &mut app.gui.profiles.new_cw,
            };
            let mut save = None;
            ui.horizontal(|ui| {
                let field = egui::TextEdit::singleline(draft)
                    .char_limit(MAX_SET_NAME_CHARS)
                    .hint_text(tr(key::WS_LINKS_SET_NAME, lang))
                    .desired_width(200.0);
                a11y::named(ui.add(field), tr(key::WS_LINKS_SET_NAME, lang));
                let button = egui::Button::new(tr(key::WS_LINKS_SAVE_CURRENT, lang));
                if ui.add_enabled(!draft.trim().is_empty(), button).clicked() {
                    save = Some(std::mem::take(draft));
                }
            });
            if let Some(name) = save {
                app.save_station_set(kind, &name);
            }
            render_set_rows(app, ui, kind, lang);
        });
}

enum SetCommand {
    StartRename(String),
    Rename(SetRename),
    CancelRename,
    Delete(String),
}

fn render_set_rows(app: &mut SpLogApp, ui: &mut egui::Ui, kind: SetKind, lang: Language) {
    let mut command = None;
    let names = set_names(&app.config, kind);
    let rename = &mut app.gui.profiles.rename;
    for name in names {
        ui.horizontal(|ui| {
            let renamed = rename
                .as_mut()
                .filter(|rename| rename.kind == kind && rename.old == name);
            if let Some(rename) = renamed {
                let label = named(key::WS_LINKS_RENAME, name, lang);
                let field = egui::TextEdit::singleline(&mut rename.new)
                    .char_limit(MAX_SET_NAME_CHARS)
                    .desired_width(200.0);
                a11y::named(ui.add(field), &label);
                if ui
                    .button(tr(key::WORKSPACE_PAGE_RENAME_APPLY, lang))
                    .clicked()
                {
                    command = Some(SetCommand::Rename(rename.clone()));
                }
                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    command = Some(SetCommand::CancelRename);
                }
                return;
            }
            ui.label(format!("• {name}"));
            let label = named(key::WS_LINKS_RENAME, name, lang);
            if a11y::named(ui.button("✏"), &label)
                .on_hover_text(&label)
                .clicked()
            {
                command = Some(SetCommand::StartRename(name.to_string()));
            }
            let label = named(key::WS_LINKS_DELETE, name, lang);
            if a11y::named(ui.button("🗑"), &label)
                .on_hover_text(&label)
                .clicked()
            {
                command = Some(SetCommand::Delete(name.to_string()));
            }
        });
    }
    match command {
        None => {}
        Some(SetCommand::StartRename(old)) => {
            app.gui.profiles.rename = Some(SetRename {
                kind,
                new: old.clone(),
                old,
            });
        }
        Some(SetCommand::CancelRename) => app.gui.profiles.rename = None,
        Some(SetCommand::Rename(rename)) => {
            match rename_set(&mut app.config, kind, &rename.old, &rename.new) {
                Ok(()) | Err(RenameError::NotFound) => {
                    app.gui.profiles.rename = None;
                    app.save_station_config();
                }
                Err(RenameError::Taken) => {
                    app.warn(Msg::new(key::WS_LINKS_NAME_TAKEN).arg("name", rename.new));
                }
                Err(RenameError::Empty) => {}
            }
        }
        Some(SetCommand::Delete(name)) => {
            delete_set(&mut app.config, kind, &name);
            app.save_station_config();
        }
    }
}

/// Zmiana wskazań profilu wybrana w oknie.
pub(crate) enum LinkEdit {
    Set(SetKind, Option<String>),
    Plugins(bool),
}

/// Co profil przełącza poza układem: zestaw CAT, zestaw CW i wtyczki.
pub(crate) fn render_links(
    ui: &mut egui::Ui,
    profile: &WorkspaceProfile,
    config: &AppConfig,
    lang: Language,
) -> Option<LinkEdit> {
    let mut edit = None;
    ui.horizontal_wrapped(|ui| {
        ui.add_space(18.0);
        for (kind, what, link) in [
            (SetKind::Cat, key::WS_LINKS_CAT, &profile.cat_profile),
            (SetKind::Cw, key::WS_LINKS_CW, &profile.cw_profile),
        ] {
            let names = set_names(config, kind);
            let shown = match link.as_deref() {
                None => tr(key::WS_LINKS_UNCHANGED, lang).to_string(),
                Some(name) if names.contains(&name) => name.to_string(),
                Some(name) => named(key::WS_LINKS_MISSING, name, lang),
            };
            let label = format!("{} ({})", tr(what, lang), profile.name);
            ui.label(tr(what, lang));
            let combo = egui::ComboBox::from_id_salt((what.as_str(), &profile.id))
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    let unchanged = tr(key::WS_LINKS_UNCHANGED, lang);
                    if ui.selectable_label(link.is_none(), unchanged).clicked() {
                        edit = Some(LinkEdit::Set(kind, None));
                    }
                    for name in names {
                        let selected = link.as_deref() == Some(name);
                        if ui.selectable_label(selected, name).clicked() {
                            edit = Some(LinkEdit::Set(kind, Some(name.to_string())));
                        }
                    }
                });
            a11y::named(combo.response, &label);
        }
        let mut switch = profile.switch_plugins;
        let text = Msg::new(key::WS_LINKS_PLUGINS)
            .arg("count", profile.enabled_plugins.len())
            .text(lang);
        if ui
            .checkbox(&mut switch, text)
            .on_hover_text(tr(key::WS_LINKS_PLUGINS_HINT, lang))
            .changed()
        {
            edit = Some(LinkEdit::Plugins(switch));
        }
    });
    edit
}

/// Zapisuje zmianę wskazań w profilu operatora.
pub(crate) fn apply_link_edit(app: &mut SpLogApp, index: usize, edit: LinkEdit) {
    let mut enabled = app.installed_plugins();
    enabled.retain(|name| !app.config.disabled_plugins.contains(name));
    let Some(profile) = app.config.workspace_profiles.get_mut(index) else {
        return;
    };
    match edit {
        LinkEdit::Set(SetKind::Cat, name) => profile.cat_profile = name,
        LinkEdit::Set(SetKind::Cw, name) => profile.cw_profile = name,
        LinkEdit::Plugins(switch) => {
            profile.switch_plugins = switch;
            profile.enabled_plugins = if switch { enabled } else { Vec::new() };
        }
    }
    app.save_station_config();
}

/// Krótki opis wskazań profilu, np. do palety poleceń.
pub(crate) fn links_text(profile: &WorkspaceProfile, lang: Language) -> String {
    let mut parts = Vec::new();
    for (what, link) in [
        (key::WS_LINKS_CAT, &profile.cat_profile),
        (key::WS_LINKS_CW, &profile.cw_profile),
    ] {
        if let Some(name) = link {
            parts.push(format!("{}: {name}", tr(what, lang)));
        }
    }
    if profile.switch_plugins {
        let count = profile.enabled_plugins.len();
        let text = Msg::new(key::WS_LINKS_PLUGINS).arg("count", count);
        parts.push(text.text(lang));
    }
    parts.join(" · ")
}

/// Wiersze pytania: wszystko, co się zmieni albo nie może się zmienić.
pub(crate) fn question_lines(
    question: &ProfileQuestion,
    connected: bool,
    plugins_on: bool,
    lang: Language,
) -> Vec<String> {
    let changes = &question.changes;
    let mut lines = vec![tr(key::WS_LINKS_LAYOUT, lang).to_string()];
    for (change, what) in [
        (&changes.cat, key::WS_LINKS_CAT),
        (&changes.cw, key::WS_LINKS_CW),
    ] {
        let message = match change {
            SetChange::Keep => continue,
            SetChange::Same(name) => Msg::new(key::WS_LINKS_SAME).arg("name", name),
            SetChange::Missing(name) => Msg::new(key::WS_LINKS_NOT_FOUND).arg("name", name),
            SetChange::Switch { from, to } => {
                let from = from.as_deref().unwrap_or(tr(key::WS_LINKS_UNSAVED, lang));
                lines.push(format!("{}: {from} → {to}", tr(what, lang)));
                continue;
            }
        };
        lines.push(message.arg("what", tr(what, lang)).text(lang));
    }
    for (names, message) in [
        (&changes.plugins.turn_on, key::WS_LINKS_PLUGINS_ON),
        (&changes.plugins.turn_off, key::WS_LINKS_PLUGINS_OFF),
        (&changes.plugins.missing, key::WS_LINKS_PLUGINS_MISSING),
    ] {
        if !names.is_empty() {
            lines.push(Msg::new(message).arg("names", names.join(", ")).text(lang));
        }
    }
    if !plugins_on && !changes.plugins.turn_on.is_empty() {
        lines.push(tr(key::WS_LINKS_ENGINE_OFF, lang).to_string());
    }
    if connected && changes.touches_radio() {
        lines.push(tr(key::WS_LINKS_RECONNECT, lang).to_string());
    }
    lines
}

/// Pytanie przed przełączeniem profilu, który zmienia coś poza układem.
pub fn render_profile_question(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(question) = &app.gui.profiles.question else {
        return;
    };
    let lang = app.gui.appearance.language;
    let title = named(key::WS_LINKS_QUESTION, &question.profile.name, lang);
    let connected = app.cat.connected || app.gui.dialogs.cw_terminal_dialog.keyer.is_some();
    let lines = question_lines(question, connected, app.config.plugins_enabled, lang);
    let transmitting = app.may_be_transmitting();
    let mut open = true;
    let mut answer = None;
    egui::Window::new(&title)
        .id(egui::Id::new(QUESTION_ID))
        .open(&mut open)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .default_width(480.0)
        .show(ctx, |ui| {
            let palette = ui.palette();
            if question.changes.unconfirmed {
                ui.colored_label(palette.warning, tr(key::WS_LINKS_UNCONFIRMED, lang));
            }
            for line in &lines {
                ui.label(format!("• {line}"));
            }
            if transmitting {
                let text = tr(key::WS_LINKS_TRANSMITTING, lang);
                let label = ui.colored_label(palette.danger, format!("⚠ {text}"));
                a11y::live_text(&label, egui::accesskit::Live::Assertive, text);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let switch = egui::Button::new(tr(key::WS_LINKS_SWITCH, lang));
                if ui.add_enabled(!transmitting, switch).clicked() {
                    answer = Some(ProfileAnswer::Switch);
                }
                if ui.button(tr(key::WS_LINKS_LAYOUT_ONLY, lang)).clicked() {
                    answer = Some(ProfileAnswer::LayoutOnly);
                }
                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    answer = Some(ProfileAnswer::Cancel);
                }
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(QUESTION_ID), &title);
    if !open {
        answer = Some(ProfileAnswer::Cancel);
    }
    if let Some(answer) = answer {
        app.answer_profile_question(answer);
    }
}
