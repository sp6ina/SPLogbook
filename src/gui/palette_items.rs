// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pozycje palety poleceń (`v1.6.0` #2, `2B`): polecenia, akcje ze skrótami, dzienniki, profile,
//! strony układu, ustawienia i polecenia pola znaku. Każda ma grupę, skrót i opis skutku,
//! a niedostępna podaje powód.

use crate::core::bandplan::AMATEUR_BANDS;
use crate::core::database::{Journal, LogDatabase};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::palette_search::{Query, rank};
use crate::core::station::workspace_profile_presets;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_entry_command::EntryPreview;
use crate::gui::app::app_history::reverse_label;
use crate::gui::app::app_shortcuts::action_name;
use crate::gui::command_palette::COMMANDS;
use crate::gui::profile_links_ui::links_text;
use crate::gui::shortcuts::{AppAction, HelpSection};
use crate::gui::state::palette::PaletteRow;
use crate::gui::state::spot_alerts::AlertTab;
use crate::gui::state::{SyncTab, ToastSeverity};
use crate::gui::theme::ThemePreset;
use crate::gui::workspace_profiles::{apply_profile, preset_text};
use eframe::egui;

/// Ile poleceń pamięta lista ostatnio używanych.
pub const RECENT_LIMIT: usize = 8;

/// Akcje skrótów, których celowo nie ma w palecie.
///
/// * `EntrySplit` działa na tekst w polu znaku; paleta ma polecenia `SPLIT` i `UP`,
/// * `OpenCommandPalette` i `EscapeCloseContext` obsługują samą paletę,
/// * `EditCell` edytuje komórkę wskazaną w tabeli; paleta ma „Tabela dziennika” i „Popraw
///   ostatnie QSO”,
/// * `ContestSaveQso`, `ContestWipeQso` i makra działają na wpis w oknie zawodów, a zapis
///   z ESM i makra nadają.
#[must_use]
pub const fn not_in_palette(action: AppAction) -> bool {
    matches!(
        action,
        AppAction::EntrySplit
            | AppAction::OpenCommandPalette
            | AppAction::EscapeCloseContext
            | AppAction::EditCell
            | AppAction::ContestSaveQso
            | AppAction::ContestWipeQso
            | AppAction::ContestMacro(_)
    )
}

/// Co robi pozycja.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    /// Numer polecenia w [`COMMANDS`].
    Command(usize),
    Action(AppAction),
    Journal(Box<Journal>),
    Station(String),
    Layout(String),
    Preset(String),
    Page(usize),
    /// Polecenie pola znaku.
    Entry(String),
    Sync(SyncTab),
    Alerts(AlertTab),
    Wizard(u8),
    Language(Language),
    Theme(ThemePreset),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    /// Stały identyfikator dla listy ostatnio używanych.
    pub id: String,
    pub group: Key,
    pub label: String,
    /// Skutek: na co przełącza albo co zrobi.
    pub detail: String,
    pub keywords: String,
    pub shortcut: String,
    pub transmits: bool,
    /// Dlaczego teraz nie działa.
    pub unavailable: Option<String>,
    pub run: Run,
}

impl PaletteItem {
    fn new(id: impl Into<String>, group: Key, label: impl Into<String>, run: Run) -> Self {
        Self {
            id: id.into(),
            group,
            label: label.into(),
            detail: String::new(),
            keywords: String::new(),
            shortcut: String::new(),
            transmits: false,
            unavailable: None,
            run,
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }

    /// Nazwa dla czytnika ekranu i ogłoszenia wyboru.
    #[must_use]
    pub fn spoken(&self, lang: Language) -> String {
        let mut parts = vec![self.label.clone()];
        if self.transmits {
            parts.push(tr(key::PALETTE_TRANSMITS, lang).to_string());
        }
        parts.push(tr(self.group, lang).to_string());
        for part in [&self.shortcut, &self.detail] {
            if !part.is_empty() {
                parts.push(part.clone());
            }
        }
        if let Some(reason) = &self.unavailable {
            parts.push(unavailable_text(reason, lang));
        }
        parts.join("; ")
    }
}

#[must_use]
pub fn unavailable_text(reason: &str, lang: Language) -> String {
    Msg::new(key::PALETTE_UNAVAILABLE)
        .arg("reason", reason)
        .text(lang)
}

const fn group_of(section: HelpSection) -> Key {
    match section {
        HelpSection::Logging => key::MENU_LOG,
        HelpSection::Transceiver => key::MENU_RADIO,
        HelpSection::Contest => key::MENU_CONTEST,
        HelpSection::Tools => key::MENU_VIEW,
    }
}

/// Zakładki okna synchronizacji; nazwy usług są takie same w każdym języku.
const SYNC_TABS: [(SyncTab, &str); 8] = [
    (SyncTab::Lotw, "LoTW"),
    (SyncTab::Eqsl, "eQSL.cc"),
    (SyncTab::Clublog, "Club Log"),
    (SyncTab::QrzHamqth, "QRZ & HamQTH"),
    (SyncTab::CloudlogHrdlog, "Cloudlog / HRDLog"),
    (SyncTab::Fldigi, "FLDigi"),
    (SyncTab::Js8Call, "JS8Call"),
    (SyncTab::N1mm, "N1MM Broadcast"),
];

const WIZARD_TABS: [Key; 5] = [
    key::WIZARD_TAB_STATION,
    key::WIZARD_TAB_RADIO,
    key::WIZARD_TAB_SERVICES,
    key::WIZARD_TAB_REFERENCE,
    key::WIZARD_TAB_APPEARANCE,
];

const ALERT_TABS: [(AlertTab, Key); 3] = [
    (AlertTab::Rules, key::ALERTS_TAB_RULES),
    (AlertTab::History, key::ALERTS_TAB_HISTORY),
    (AlertTab::Limits, key::ALERTS_TAB_LIMITS),
];

/// Polecenia pola znaku bez argumentu, z opisem z okna pomocy.
const ENTRY_COMMANDS: [(&str, Key); 20] = [
    ("CW", key::ENTRY_CMD_HELP_MODE),
    ("SSB", key::ENTRY_CMD_HELP_MODE),
    ("USB", key::ENTRY_CMD_HELP_MODE),
    ("LSB", key::ENTRY_CMD_HELP_MODE),
    ("AM", key::ENTRY_CMD_HELP_MODE),
    ("FM", key::ENTRY_CMD_HELP_MODE),
    ("RTTY", key::ENTRY_CMD_HELP_MODE),
    ("FT8", key::ENTRY_CMD_HELP_MODE),
    ("FT4", key::ENTRY_CMD_HELP_MODE),
    ("PSK31", key::ENTRY_CMD_HELP_MODE),
    ("SPLIT", key::ENTRY_CMD_HELP_SPLIT_SWITCH),
    ("NOSPLIT", key::ENTRY_CMD_HELP_SPLIT_SWITCH),
    ("UP", key::ENTRY_CMD_HELP_UP),
    ("DOWN", key::ENTRY_CMD_HELP_UP),
    ("RUN", key::ENTRY_CMD_HELP_SESSION),
    ("S&P", key::ENTRY_CMD_HELP_SESSION),
    ("SPOT", key::ENTRY_CMD_HELP_SPOT),
    ("SPOTME", key::ENTRY_CMD_HELP_SPOT),
    ("OPON", key::ENTRY_CMD_HELP_OPERATOR),
    ("OPOFF", key::ENTRY_CMD_HELP_OPERATOR),
];

fn joined(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" · ")
}

/// „Teraz → po zmianie”.
fn from_to(from: &str, to: &str) -> String {
    let from = if from.trim().is_empty() { "—" } else { from };
    format!("{from} → {to}")
}

impl SpLogApp {
    /// Wszystkie pozycje palety z bieżącymi skrótami i opisami.
    pub(crate) fn palette_items(&self) -> Vec<PaletteItem> {
        let lang = self.lang();
        let mut items = Vec::with_capacity(COMMANDS.len() + 96);
        for (index, command) in COMMANDS.iter().enumerate() {
            let label = tr(command.label_key, lang);
            let run = Run::Command(index);
            let item = PaletteItem::new(command.label_key.as_str(), command.group, label, run);
            items.push(PaletteItem {
                shortcut: command
                    .action
                    .map_or_else(String::new, |action| self.shortcut_label(action)),
                transmits: command.action == Some(AppAction::PttOn),
                ..item.keywords(command.keywords)
            });
        }
        self.action_items(&mut items, lang);
        self.switch_items(&mut items, lang);
        settings_items(&mut items, lang);
        for (text, description) in ENTRY_COMMANDS {
            items.push(self.entry_item(text, tr(description, lang)));
        }
        for band in AMATEUR_BANDS {
            let description = tr(key::ENTRY_CMD_HELP_BAND, lang);
            items.push(self.entry_item(&band.name.to_uppercase(), description));
        }
        for item in &mut items {
            if item.unavailable.is_none() {
                item.unavailable = self.palette_refusal(&item.run);
            }
        }
        items
    }

    /// Akcje ze skrótami, których nie ma wśród poleceń. Nowa akcja trafia tu sama.
    fn action_items(&self, items: &mut Vec<PaletteItem>, lang: Language) {
        for action in AppAction::ALL {
            let listed = COMMANDS.iter().any(|c| c.action == Some(action));
            if listed || not_in_palette(action) {
                continue;
            }
            let label = match action {
                AppAction::Undo => reverse_label(self, true),
                AppAction::Redo => reverse_label(self, false),
                _ => action_name(action, lang),
            };
            let group = group_of(action.help_section());
            let item = PaletteItem::new(action.id(), group, label, Run::Action(action));
            items.push(PaletteItem {
                shortcut: self.shortcut_label(action),
                transmits: action.transmits(),
                detail: match action {
                    AppAction::BestSuggestion => self
                        .best_suggestion()
                        .map_or_else(String::new, |suggestion| suggestion.call.clone()),
                    _ => String::new(),
                },
                ..item.keywords(action.id().replace('_', " "))
            });
        }
    }

    /// Dzienniki, profile stacji i układu oraz strony: opis podaje, na co przełącza.
    fn switch_items(&self, items: &mut Vec<PaletteItem>, lang: Language) {
        let named = |text: Key, name: &str| Msg::new(text).arg("name", name).text(lang);
        for journal in &self.gui.palette.journals {
            let after = joined(&[
                journal.shown_name(lang),
                &journal.station_callsign,
                &journal.my_gridsquare,
            ]);
            let item = PaletteItem::new(
                format!("journal:{}", journal.id),
                key::MENU_LOG,
                named(key::PALETTE_JOURNAL, journal.shown_name(lang)),
                Run::Journal(Box::new(journal.clone())),
            );
            let detail = from_to(self.active_journal.shown_name(lang), &after);
            items.push(item.detail(detail).keywords("journal logbook switch"));
        }
        let station = &self.config.station;
        for profile in &self.config.station_profiles {
            let name = if profile.name.is_empty() {
                &profile.callsign
            } else {
                &profile.name
            };
            let after = joined(&[&profile.callsign, &profile.gridsquare, &profile.city]);
            let before = joined(&[&station.callsign, &station.gridsquare]);
            let item = PaletteItem::new(
                format!("station:{}", profile.id),
                key::MENU_RADIO,
                named(key::PALETTE_STATION, name),
                Run::Station(profile.id.clone()),
            );
            let detail = from_to(&before, &after);
            items.push(item.detail(detail).keywords("station profile switch"));
        }
        for profile in &self.config.workspace_profiles {
            let item = PaletteItem::new(
                format!("layout:{}", profile.id),
                key::MENU_WORKSPACE,
                named(key::PALETTE_LAYOUT, &profile.name),
                Run::Layout(profile.id.clone()),
            );
            let links = links_text(profile, lang);
            let item = item.detail(joined(&[&profile.description, &links]));
            items.push(item.keywords("workspace layout profile"));
        }
        for preset in workspace_profile_presets() {
            let (name, description) = preset_text(&preset, lang);
            let item = PaletteItem::new(
                format!("preset:{}", preset.id),
                key::MENU_WORKSPACE,
                named(key::PALETTE_LAYOUT, &name),
                Run::Preset(preset.id.clone()),
            );
            items.push(item.detail(description).keywords("workspace layout preset"));
        }
        for (index, page) in self.workspace_pages().iter().enumerate() {
            let item = PaletteItem::new(
                format!("page:{index}"),
                key::MENU_WORKSPACE,
                named(key::PALETTE_PAGE, &page.name),
                Run::Page(index),
            );
            items.push(item.keywords("workspace page tab"));
        }
    }

    /// Polecenie pola znaku z dokładnym skutkiem, a przy odmowie z powodem.
    fn entry_item(&self, text: &str, description: &str) -> PaletteItem {
        let run = Run::Entry(text.to_string());
        let id = format!("entry:{text}");
        let item = PaletteItem::new(id, key::ENTRY_CMD_HELP_TITLE, text, run).keywords(description);
        match self.command_preview(text) {
            Some(EntryPreview::Action(effect)) => item.detail(effect),
            Some(EntryPreview::Refusal(reason)) => PaletteItem {
                unavailable: Some(reason),
                ..item
            },
            None => item,
        }
    }

    /// Polecenie wpisane w całości, np. `14025` albo `UP 2`. Same litery to nazwa pozycji
    /// z listy, więc tu liczy się tylko wpis z cyfrą.
    fn typed_command(&self, query: &str) -> Option<PaletteItem> {
        let query = query.trim();
        if !query.contains(|c: char| c.is_ascii_digit()) {
            return None;
        }
        self.command_preview(query)?;
        Some(self.entry_item(&query.to_uppercase(), ""))
    }

    /// Powód, dla którego pozycja teraz nie działa. Sprawdzany przy budowie listy i ponownie
    /// przed wykonaniem. O nadawaniu decyduje tylko centralny dispatcher PTT.
    fn palette_refusal(&self, run: &Run) -> Option<String> {
        let lang = self.lang();
        let because = |refused: bool, reason: Key| refused.then(|| tr(reason, lang).to_string());
        let active = |same: bool| because(same, key::PALETTE_ALREADY_ACTIVE);
        let history = &self.log_view.history;
        match run {
            Run::Command(index) => match COMMANDS[*index].label_key {
                key::CMD_CONNECT_CLUSTER => {
                    because(self.cluster.connected, key::PALETTE_CLUSTER_CONNECTED)
                }
                key::CMD_DISCONNECT_CLUSTER => {
                    because(!self.cluster.connected, key::PALETTE_CLUSTER_OFF)
                }
                key::QSO_DELETE => because(
                    self.log_view.selected_qso_ids.is_empty(),
                    key::PALETTE_NOTHING_SELECTED,
                ),
                key::CMD_SAVE_QSO => because(
                    self.entry.callsign.trim().is_empty(),
                    key::PALETTE_NO_CALLSIGN,
                ),
                _ => None,
            },
            Run::Action(action) => match action {
                AppAction::Undo => {
                    because(history.undo_hint().is_none(), key::PALETTE_NOTHING_TO_UNDO)
                }
                AppAction::Redo => {
                    because(history.redo_hint().is_none(), key::PALETTE_NOTHING_TO_REDO)
                }
                AppAction::BestSuggestion => {
                    because(self.best_suggestion().is_none(), key::PALETTE_NO_SUGGESTION)
                }
                AppAction::LookupQrz => because(
                    self.entry.callsign.trim().len() < 3,
                    key::PALETTE_NO_CALLSIGN,
                ),
                AppAction::ToggleContestMode => {
                    let session = self.contest.session.as_ref();
                    let ready = session.is_some_and(|s| s.belongs_to(&self.active_journal.id));
                    because(!ready, key::ENTRY_CMD_ERR_NO_SESSION)
                }
                AppAction::PreviousWorkspacePage | AppAction::NextWorkspacePage => {
                    because(self.workspace_pages().len() < 2, key::PALETTE_ONE_PAGE)
                }
                _ => None,
            },
            Run::Journal(journal) => active(journal.id == self.active_journal.id),
            Run::Station(id) => active(*id == self.config.active_profile_id),
            Run::Page(index) => active(*index == self.active_workspace_page()),
            Run::Language(language) => active(*language == lang),
            Run::Theme(preset) => active(*preset == self.gui.appearance.theme_preset),
            Run::Entry(text) => match self.command_preview(text) {
                Some(EntryPreview::Refusal(reason)) => Some(reason),
                _ => None,
            },
            Run::Layout(_) | Run::Preset(_) | Run::Sync(_) | Run::Alerts(_) | Run::Wizard(_) => {
                None
            }
        }
    }

    /// Buduje listę po otwarciu palety i wynik po zmianie zapytania.
    pub(crate) fn refresh_palette(&mut self, ctx: &egui::Context) {
        let lang = self.lang();
        let mut rebuild = self
            .gui
            .palette
            .shown_for
            .as_ref()
            .is_none_or(|(_, shown)| *shown != lang);
        if self.gui.palette.shown_for.is_none() {
            self.read_palette_journals(ctx);
        }
        let palette = &mut self.gui.palette;
        if let Some(journals) = palette
            .journals_pending
            .as_ref()
            .and_then(|pending| pending.try_recv().ok())
        {
            palette.journals = journals;
            palette.journals_pending = None;
            rebuild = true;
        }
        // Zaznaczenie zostaje na tej samej pozycji, gdy dojdą dzienniki.
        let kept = self.selected_palette_row().map(|row| {
            self.gui.palette.items[self.gui.palette.rows[row].item]
                .id
                .clone()
        });
        if rebuild {
            let items = self.palette_items();
            self.gui.palette.listed = items.len();
            self.gui.palette.items = items;
        }
        let query = self.gui.chrome.command_palette_query.clone();
        let shown = self.gui.palette.shown_for.as_ref();
        let changed = shown.is_none_or(|(text, _)| *text != query);
        if !rebuild && !changed {
            return;
        }
        let typed = self.typed_command(&query);
        let palette = &mut self.gui.palette;
        palette.items.truncate(palette.listed);
        palette.rows = if Query::new(&query).is_empty() {
            all_rows(&palette.items, &self.config.palette.recent)
        } else {
            found_rows(&palette.items, &query)
        };
        if let Some(typed) = typed {
            let shown = palette.items.iter().any(|item| item.id == typed.id);
            if !shown {
                let marked = (0..typed.label.chars().count()).collect();
                palette.items.push(typed);
                let row = PaletteRow {
                    item: palette.items.len() - 1,
                    marked,
                    recent: false,
                };
                palette.rows.insert(0, row);
            }
        }
        if changed {
            palette.moved = false;
            palette.scroll_to_selected = true;
        } else if let Some(kept) = kept {
            let mut rows = palette.rows.iter();
            if let Some(row) = rows.position(|row| palette.items[row.item].id == kept) {
                self.gui.chrome.command_palette_selected = row;
            }
        }
        palette.shown_for = Some((query, lang));
    }

    /// Lista dzienników z puli odczytu, poza wątkiem okna.
    fn read_palette_journals(&mut self, ctx: &egui::Context) {
        let (send, receive) = std::sync::mpsc::channel();
        let (db, ctx) = (self.services.db.clone(), ctx.clone());
        let read = move || match db.read_blocking(LogDatabase::get_all_journals) {
            Ok(journals) => {
                let _ = send.send(journals);
                ctx.request_repaint();
            }
            Err(e) => log::warn!("the journal list could not be read: {e}"),
        };
        let thread = std::thread::Builder::new().name("palette-journals".into());
        match thread.spawn(read) {
            Ok(_) => self.gui.palette.journals_pending = Some(receive),
            Err(e) => log::warn!("the journal list could not be read: {e}"),
        }
    }

    /// Pozycja zaznaczona teraz. Polecenie, które nadaje, nie jest zaznaczone, dopóki operator
    /// nie wskaże go strzałką.
    pub(crate) fn selected_palette_row(&self) -> Option<usize> {
        let palette = &self.gui.palette;
        let last = palette.rows.len().checked_sub(1)?;
        let row = self.gui.chrome.command_palette_selected.min(last);
        let transmits = palette.items[palette.rows[row].item].transmits;
        (palette.moved || !transmits).then_some(row)
    }

    /// Przesuwa zaznaczenie. Pierwsza strzałka w dół zaznacza polecenie, które nadaje.
    pub(crate) fn move_palette_selection(&mut self, down: bool) {
        let Some(last) = self.gui.palette.rows.len().checked_sub(1) else {
            return;
        };
        let row = match (self.selected_palette_row(), down) {
            (Some(row), true) => (row + 1).min(last),
            (Some(row), false) => row.saturating_sub(1),
            (None, true) => 0,
            (None, false) => return,
        };
        self.gui.chrome.command_palette_selected = row;
        self.gui.palette.moved = true;
        self.gui.palette.scroll_to_selected = true;
    }

    /// Wykonuje pozycję. Odmowę podaje w powiadomieniu.
    pub(crate) fn run_palette_item(&mut self, ctx: &egui::Context, item: &PaletteItem) {
        if let Some(reason) = self.palette_refusal(&item.run) {
            let text = unavailable_text(&reason, self.lang());
            let text = format!("{}: {text}", item.label);
            self.gui
                .chrome
                .push_status_toast(ToastSeverity::Warning, text);
            return;
        }
        if !item.transmits {
            self.remember_command(&item.id);
        }
        match &item.run {
            Run::Command(index) => (COMMANDS[*index].run)(self),
            Run::Action(action) => self.run_action(ctx, *action),
            Run::Journal(journal) => self.switch_active_journal((**journal).clone()),
            Run::Station(id) => self.activate_station_profile(id),
            Run::Layout(id) => {
                let mut profiles = self.config.workspace_profiles.iter();
                if let Some(profile) = profiles.find(|p| p.id == *id).cloned() {
                    self.request_profile(&profile);
                }
            }
            Run::Preset(id) => {
                let mut presets = workspace_profile_presets().into_iter();
                if let Some(preset) = presets.find(|p| p.id == *id) {
                    apply_profile(self, &preset);
                }
            }
            Run::Page(index) => self.switch_workspace_page(*index),
            Run::Entry(text) => self.run_command_text(text),
            Run::Sync(tab) => {
                self.online.show_online_sync_window = true;
                self.online.active_tab = *tab;
            }
            Run::Alerts(tab) => {
                self.open_spot_alerts();
                self.cluster.alerts.window.tab = *tab;
            }
            Run::Wizard(tab) => {
                self.gui.chrome.show_welcome_wizard = true;
                self.gui.chrome.wizard_tab = *tab;
            }
            Run::Language(language) => {
                self.gui.appearance.language = *language;
                self.save_station_config();
            }
            Run::Theme(preset) => {
                self.gui.appearance.theme_preset = *preset;
                self.save_station_config();
            }
        }
    }

    /// Dopisuje polecenie do ostatnio używanych.
    fn remember_command(&mut self, id: &str) {
        let settings = &mut self.config.palette;
        if !settings.remember_recent || settings.recent.first().is_some_and(|last| last == id) {
            return;
        }
        settings.recent.retain(|other| other != id);
        settings.recent.insert(0, id.to_string());
        settings.recent.truncate(RECENT_LIMIT);
        self.save_station_config();
    }

    /// Włącza albo wyłącza pamiętanie; wyłączenie kasuje listę.
    pub(crate) fn set_palette_recent(&mut self, remember: bool) {
        self.config.palette.remember_recent = remember;
        self.config.palette.recent.clear();
        self.save_station_config();
        self.gui.palette.shown_for = None;
    }
}

fn settings_items(items: &mut Vec<PaletteItem>, lang: Language) {
    let sync = tr(key::CMD_ONLINE_SYNC, lang);
    let mut add = |id: String, title: &str, name: &str, words: &str, run: Run| {
        let item = PaletteItem::new(id, key::MENU_SETTINGS, format!("{title}: {name}"), run);
        items.push(item.keywords(words));
    };
    for (index, tab) in (0_u8..).zip(WIZARD_TABS) {
        let title = tr(key::WIZARD_SETUP_STATION, lang);
        let run = Run::Wizard(index);
        add(
            format!("wizard:{index}"),
            title,
            tr(tab, lang),
            "settings",
            run,
        );
    }
    for (tab, name) in SYNC_TABS {
        let run = Run::Sync(tab);
        add(format!("sync:{name}"), sync, name, "settings password", run);
    }
    for (tab, name) in [
        (SyncTab::Databases, key::SYNC_TAB_DATABASES),
        (SyncTab::Queue, key::SYNC_TAB_QUEUE),
    ] {
        let id = format!("sync:{}", name.as_str());
        add(id, sync, tr(name, lang), "settings", Run::Sync(tab));
    }
    for (tab, name) in ALERT_TABS {
        let title = tr(key::ALERTS_WINDOW_TITLE, lang);
        let id = format!("alerts:{}", name.as_str());
        add(id, title, tr(name, lang), "settings", Run::Alerts(tab));
    }
    for language in Language::ALL {
        let id = format!("language:{}", language.display_name());
        let name = language.menu_name();
        let title = tr(key::SETTINGS_LANGUAGE, lang);
        let run = Run::Language(language);
        add(id, title, &name, "language", run);
    }
    for preset in ThemePreset::ALL {
        let title = tr(key::THEME_MENU, lang);
        let run = Run::Theme(preset);
        let id = format!("theme:{}", preset.id());
        let name = preset.label(lang);
        add(id, title, name, "theme colors", run);
    }
}

/// Bez zapytania: ostatnio używane, potem cała lista w stałej kolejności.
fn all_rows(items: &[PaletteItem], recent: &[String]) -> Vec<PaletteRow> {
    let row = |item: usize, recent: bool| PaletteRow {
        item,
        marked: Vec::new(),
        recent,
    };
    let used: Vec<usize> = recent
        .iter()
        .filter_map(|id| items.iter().position(|item| item.id == *id))
        .filter(|index| !items[*index].transmits)
        .collect();
    let rest = (0..items.len()).filter(|index| !used.contains(index));
    let rest: Vec<PaletteRow> = rest.map(|index| row(index, false)).collect();
    used.iter()
        .map(|index| row(*index, true))
        .chain(rest)
        .collect()
}

fn found_rows(items: &[PaletteItem], query: &str) -> Vec<PaletteRow> {
    let words: Vec<String> = items
        .iter()
        .map(|item| format!("{} {}", item.keywords, item.detail))
        .collect();
    let names = items.iter().zip(&words);
    let names = names.map(|(item, words)| (item.label.as_str(), words.as_str()));
    let found = rank(&Query::new(query), names).into_iter();
    found
        .map(|(item, found)| PaletteRow {
            item,
            marked: found.marked,
            recent: false,
        })
        .collect()
}
