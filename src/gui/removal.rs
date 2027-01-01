// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Jedno pytanie przed usunięciem ustawień i plików operatora, których nie da się przywrócić
//! (`G-13-LOW-01`, `D-12-LOW-04`, `D-12-LOW-16`, `G-12-LOW-04`, `D-13-LOW-07`). Drobiazgi, które
//! łatwo wpisać od nowa, program usuwa bez pytania.

use super::a11y;
use super::app::SpLogApp;
use super::theme::tokens::SPACE_SM;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::profile_links::SetKind;
use eframe::egui;

/// Co zniknie po zgodzie operatora. Pozycje mają identyfikator albo nazwę, a nie numer na liście,
/// bo lista może się zmienić, zanim operator odpowie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Removal {
    StationProfile(String),
    Equipment(String),
    /// Profil układu okien, po nazwie.
    Layout(String),
    Page(usize),
    Set(SetKind, String),
    ClusterServer {
        host: String,
        port: u16,
    },
    ColumnPreset(String),
    CalendarFile(u32),
    /// Układ pulpitu wraca do domyślnego.
    ResetLayout,
    /// Zmiany w oknie klubów, których operator nie zapisał.
    ClubEdits(ClubsNext),
}

/// Co zrobi okno klubów po porzuceniu zmian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClubsNext {
    Reload,
    Import,
    Close,
}

/// Pytanie, które czeka na odpowiedź.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemovalQuestion {
    pub(crate) what: Removal,
    /// Nazwa pozycji w chwili pytania.
    pub(crate) name: String,
}

impl RemovalQuestion {
    fn text(&self, lang: Language) -> String {
        match &self.what {
            Removal::ResetLayout => tr(key::REMOVAL_ASK_LAYOUT, lang).to_string(),
            Removal::ClubEdits(_) => tr(key::REMOVAL_ASK_CLUBS, lang).to_string(),
            Removal::CalendarFile(_) => Msg::new(key::REMOVAL_ASK_CALENDAR)
                .arg("name", &self.name)
                .text(lang),
            _ => Msg::new(key::REMOVAL_ASK)
                .arg("name", &self.name)
                .text(lang),
        }
    }

    const fn confirm(&self) -> Key {
        match self.what {
            Removal::ResetLayout => key::TOOLBAR_RESTORE_DEFAULTS,
            Removal::ClubEdits(_) => key::REMOVAL_DISCARD,
            _ => key::BTN_DELETE,
        }
    }
}

const QUESTION_ID: &str = "removal_question";

impl SpLogApp {
    /// Pyta, zanim coś zniknie. Nowe pytanie zastępuje poprzednie, na które nikt nie odpowiedział.
    pub(crate) fn ask_removal(&mut self, what: Removal, name: impl Into<String>) {
        let name = name.into();
        self.gui.dialogs.removal = Some(RemovalQuestion { what, name });
    }

    /// Operator się zgodził.
    pub(crate) fn confirm_removal(&mut self) {
        let Some(RemovalQuestion { what, name }) = self.gui.dialogs.removal.take() else {
            return;
        };
        let config = &mut self.config;
        match what {
            Removal::StationProfile(id) => {
                // Ostatni profil zostaje.
                if config.station_profiles.len() < 2 {
                    return;
                }
                config.station_profiles.retain(|profile| profile.id != id);
                if config.active_profile_id == id
                    && let Some(next) = config.station_profiles.first()
                {
                    let next = next.id.clone();
                    self.activate_station_profile(&next);
                }
            }
            Removal::Equipment(id) => return self.delete_equipment_item(&id),
            Removal::Layout(name) => config.workspace_profiles.retain(|p| p.name != name),
            Removal::Page(index) => {
                let same = config.workspace_pages.get(index);
                if same.is_some_and(|page| page.name == name) {
                    self.remove_workspace_page(index);
                }
                return;
            }
            Removal::Set(kind, name) => {
                crate::core::profile_links::delete_set(config, kind, &name);
            }
            Removal::ClusterServer { host, port } => {
                let all = &mut config.custom_clusters;
                let at = all
                    .iter()
                    .position(|c| c.host == host && c.port == port && c.name == name);
                if let Some(at) = at {
                    all.remove(at);
                }
            }
            Removal::ColumnPreset(name) => {
                config.logbook_column_presets.retain(|p| p.name != name);
            }
            Removal::CalendarFile(number) => return self.remove_calendar_file(number),
            Removal::ResetLayout => self.reset_panel_layout(),
            Removal::ClubEdits(next) => return self.discard_club_edits(next),
        }
        self.save_station_config();
    }
}

/// Okno z pytaniem; `Esc` i zamknięcie znaczą „zostaw”.
pub(crate) fn render_removal_question(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(question) = &app.gui.dialogs.removal else {
        return;
    };
    let lang = app.lang();
    let title = tr(key::REMOVAL_TITLE, lang);
    let (text, confirm) = (question.text(lang), tr(question.confirm(), lang));
    let mut open = true;
    let mut answer = None;
    egui::Window::new(title)
        .id(egui::Id::new(QUESTION_ID))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(text);
            ui.add_space(SPACE_SM);
            ui.horizontal_wrapped(|ui| {
                if ui.button(confirm).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    answer = Some(false);
                }
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(QUESTION_ID), title);
    match answer {
        Some(true) => app.confirm_removal(),
        Some(false) => app.gui.dialogs.removal = None,
        None if !open => app.gui.dialogs.removal = None,
        None => {}
    }
}
