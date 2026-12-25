// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Alerty spotów” (`v1.6.0` #1, `1D`): reguły z podglądem, historia, cisza i limity.

use crate::cluster::aggregator::SpotKey;
use crate::cluster::telnet::DxSpot;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::lotw_users::{LotwListError, LotwUser};
use crate::core::spot_alert::rule::{MAX_RULES, RATE_RANGE};
use crate::core::spot_alert::{
    AlertAction, AlertConditions, AlertRecord, AlertRule, Condition, RuleProblem, Silence,
    SpotAlertSettings, StoredRule,
};
use crate::core::spot_need::SpotNeed;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::spot_alert_editor::{self, condition_name};
use crate::gui::state::spot_alerts::AlertTab;
use crate::gui::theme::ThemeExt;
use crate::media::sounds;
use eframe::egui;

const WINDOW_ID: &str = "spot_alerts_window";

fn problem_text(problem: RuleProblem, lang: Language) -> String {
    Msg::new(match problem {
        RuleProblem::Unreadable => key::ALERTS_PROBLEM_UNREADABLE,
        RuleProblem::NoConditions => key::ALERTS_PROBLEM_NO_CONDITIONS,
        RuleProblem::TooLong => key::ALERTS_PROBLEM_TOO_LONG,
        RuleProblem::OverLimit => {
            return Msg::new(key::ALERTS_PROBLEM_OVER_LIMIT)
                .arg("count", MAX_RULES)
                .text(lang);
        }
    })
    .text(lang)
}

/// Data UTC w zapisie RRRR-MM-DD.
fn utc_date(time: std::time::SystemTime) -> Option<String> {
    let time = jiff::Timestamp::try_from(time).ok()?;
    Some(time.strftime("%Y-%m-%d").to_string())
}

impl SpLogApp {
    /// Otwiera okno: historię, gdy są nieprzeczytane alerty, a bez nich reguły.
    pub(crate) fn open_spot_alerts(&mut self) {
        let alerts = &mut self.cluster.alerts;
        alerts.window.open = true;
        alerts.window.tab = if alerts.engine.unread() > 0 {
            AlertTab::History
        } else {
            AlertTab::Rules
        };
    }

    /// Kiedy stacja ostatnio wysłała do LoTW, według listy użytkowników: wiersz podpowiedzi.
    pub(crate) fn lotw_line(&self, call: &str) -> Option<String> {
        let user = self.cluster.alerts.lotw.find(call)?;
        let message = match user {
            LotwUser::Exact(_) => key::ALERTS_LOTW_LAST_UPLOAD,
            LotwUser::BaseCall(_) => key::ALERTS_LOTW_BASE_UPLOAD,
        };
        let date = user.last_upload().to_string();
        Some(Msg::new(message).arg("date", date).text(self.lang()))
    }

    /// Kolumna listy klastra: data ostatniego wysłania dokładnie tego znaku. O znaku podstawowym
    /// mówi tylko podpowiedź, bo to inna odpowiedź.
    pub(crate) fn lotw_upload_text(&self, call: &str) -> String {
        match self.cluster.alerts.lotw.find(call) {
            Some(user @ LotwUser::Exact(_)) => user.last_upload().to_string(),
            _ => String::new(),
        }
    }

    pub(crate) fn lang(&self) -> Language {
        self.gui.appearance.language
    }

    /// Czy działa filtr użytkowników LoTW. Bez wczytanej listy niczego nie ukrywa.
    pub(crate) fn lotw_filter_active(&self) -> bool {
        self.config.cluster_spots.lotw_only && self.cluster.alerts.lotw.users().is_some()
    }

    /// Czy filtr ukrywa stację. Liczy się dokładny znak: `DL1ABC/P` to inny wpis niż `DL1ABC`.
    pub(crate) fn hides_without_lotw(&self, call: &str) -> bool {
        self.lotw_filter_active()
            && !matches!(
                self.cluster.alerts.lotw.find(call),
                Some(LotwUser::Exact(_))
            )
    }

    /// Stan listy użytkowników LoTW słownie i czy to ostrzeżenie.
    pub(crate) fn lotw_list_text(&self) -> (String, bool) {
        let lang = self.lang();
        let lotw = &self.cluster.alerts.lotw;
        let update = tr(key::REF_UPDATE_ONLINE_DBS, lang);
        let (text, warning) = match (lotw.error(), lotw.users()) {
            (Some(LotwListError::Missing), None) => (key::ALERTS_LOTW_MISSING, true),
            (Some(_), _) => (key::ALERTS_LOTW_BAD_FILE, true),
            (None, Some(users)) => {
                let date = lotw.file_time().and_then(utc_date).unwrap_or_default();
                let text = Msg::new(key::ALERTS_LOTW_LOADED)
                    .arg("count", users.len())
                    .arg("date", date);
                return (text.text(lang), false);
            }
            (None, None) => (key::ALERTS_LOTW_LOADING, false),
        };
        (Msg::new(text).arg("command", update).text(lang), warning)
    }

    /// Czy ten znak ma eQSL AG: wiersz podpowiedzi. Bez listy nic, bo tego nie wiadomo.
    pub(crate) fn ag_line(&self, call: &str) -> Option<String> {
        let member = self.cluster.alerts.eqsl_ag.find(call)?;
        let text = match member.last_upload {
            _ if member.base_call => Msg::new(key::ALERTS_AG_BASE),
            Some(date) => Msg::new(key::ALERTS_AG_MEMBER_DATE).arg("date", date),
            None => Msg::new(key::ALERTS_AG_MEMBER),
        };
        Some(text.text(self.lang()))
    }

    /// Kolumna eQSL AG: `✔` dla dokładnie tego znaku, `—` dla stacji spoza listy, `?` bez listy.
    pub(crate) fn ag_text(&self, call: &str) -> &'static str {
        let list = &self.cluster.alerts.eqsl_ag;
        match (list.users(), list.find(call)) {
            (None, _) => "?",
            (_, Some(member)) if !member.base_call => "✔",
            _ => "—",
        }
    }

    /// Czy działa filtr eQSL AG. Bez wczytanej listy niczego nie ukrywa.
    pub(crate) fn ag_filter_active(&self) -> bool {
        self.config.cluster_spots.eqsl_ag_only && self.cluster.alerts.eqsl_ag.users().is_some()
    }

    /// Czy filtr ukrywa stację. Liczy się dokładny znak, jak w [`Self::hides_without_lotw`].
    pub(crate) fn hides_without_ag(&self, call: &str) -> bool {
        self.ag_filter_active()
            && (self.cluster.alerts.eqsl_ag.find(call)).is_none_or(|member| member.base_call)
    }

    /// Stan listy eQSL AG słownie i czy to ostrzeżenie. Data pochodzi z samej listy, a gdy jej
    /// nie podaje — z pliku.
    pub(crate) fn ag_list_text(&self) -> (String, bool) {
        let lang = self.lang();
        let list = &self.cluster.alerts.eqsl_ag;
        let (text, warning) = match (list.error(), list.users()) {
            (Some(LotwListError::Missing), None) => (key::ALERTS_AG_MISSING, true),
            (Some(_), _) => (key::ALERTS_AG_BAD_FILE, true),
            (None, Some(members)) => {
                let as_of = members.as_of().map(|date| date.to_string());
                let date = as_of.or_else(|| list.file_time().and_then(utc_date));
                let text = Msg::new(key::ALERTS_AG_LOADED)
                    .arg("count", members.len())
                    .arg("date", date.unwrap_or_default());
                return (text.text(lang), false);
            }
            (None, None) => (key::ALERTS_AG_LOADING, false),
        };
        let update = tr(key::REF_UPDATE_ONLINE_DBS, lang);
        (Msg::new(text).arg("command", update).text(lang), warning)
    }
}

pub fn render_spot_alerts_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.cluster.alerts.window.open {
        return;
    }
    let lang = app.lang();
    let title = tr(key::ALERTS_WINDOW_TITLE, lang);
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([620.0, 620.0])
        .min_size([420.0, 300.0])
        .resizable(true)
        .vscroll(false)
        .show(ctx, |ui| render_spot_alerts_body(app, ui));
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        app.cluster.alerts.window.open = false;
        app.cluster.alerts.window.proposed = None;
    }
}

pub(crate) fn render_spot_alerts_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let mut settings = app.config.spot_alerts.clone();
    if !app.config.notifications.spot_alerts {
        ui.colored_label(palette.warning, tr(key::ALERTS_SWITCHED_OFF, lang));
    }
    if let Some(rule) = app.cluster.alerts.window.proposed.take() {
        render_proposed(app, ui, &mut settings, rule);
        save_changes(app, settings);
        return;
    }
    render_silence(app, ui, &mut settings);
    ui.separator();
    ui.horizontal(|ui| {
        let tab = &mut app.cluster.alerts.window.tab;
        for (option, name) in [
            (AlertTab::Rules, key::ALERTS_TAB_RULES),
            (AlertTab::History, key::ALERTS_TAB_HISTORY),
            (AlertTab::Limits, key::ALERTS_TAB_LIMITS),
        ] {
            ui.selectable_value(tab, option, tr(name, lang));
        }
    });
    ui.separator();
    let mut tune = None;
    match app.cluster.alerts.window.tab {
        AlertTab::Rules => {
            egui::ScrollArea::vertical()
                .id_salt("alert_rules")
                .auto_shrink([false, false])
                .show(ui, |ui| render_rules(app, ui, &mut settings));
        }
        AlertTab::History => tune = render_history(app, ui),
        AlertTab::Limits => render_limits(app, ui, &mut settings),
    }
    save_changes(app, settings);
    if let Some(spot) = tune {
        app.tune_to_cluster_spot(&spot);
    }
}

fn save_changes(app: &mut SpLogApp, settings: SpotAlertSettings) {
    if settings != app.config.spot_alerts {
        app.config.spot_alerts = settings;
        app.save_station_config();
    }
}

/// Gotowa reguła do sprawdzenia: zapisuje się dopiero po zatwierdzeniu.
fn render_proposed(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    settings: &mut SpotAlertSettings,
    mut rule: AlertRule,
) {
    let lang = app.lang();
    let palette = ui.palette();
    ui.strong(tr(key::ALERTS_PROPOSED, lang));
    if !settings.has_room() {
        let text = Msg::new(key::ALERTS_PROPOSED_NO_ROOM).arg("n", MAX_RULES);
        ui.colored_label(palette.warning, text.text(lang));
    }
    if let Some(problem) = rule.problem() {
        ui.colored_label(palette.warning, problem_text(problem, lang));
    }
    let mut decision = None;
    ui.horizontal(|ui| {
        let save = egui::Button::new(tr(key::ALERTS_PROPOSED_SAVE, lang));
        if ui.add_enabled(settings.has_room(), save).clicked() {
            decision = Some(true);
        }
        if ui.button(tr(key::ALERTS_PROPOSED_DROP, lang)).clicked() {
            decision = Some(false);
        }
    });
    ui.separator();
    let transmitting = app.alert_moment(0).transmitting;
    let drafts = &mut app.cluster.alerts.window.drafts;
    let prefixes = &app.services.prefix_matcher;
    egui::ScrollArea::vertical()
        .id_salt("alert_proposed")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let sound =
                spot_alert_editor::render(ui, &mut rule, drafts, prefixes, transmitting, lang);
            if let Some(sound) = sound {
                sounds::play(sound.into());
            }
        });
    let window = &mut app.cluster.alerts.window;
    match decision {
        None => window.proposed = Some(rule),
        Some(false) => {}
        Some(true) => {
            rule.id = settings.free_id();
            settings.rules.push(rule.into());
            window.selected = settings.rules.len() - 1;
            window.tab = AlertTab::Rules;
        }
    }
}

fn render_silence(app: &mut SpLogApp, ui: &mut egui::Ui, settings: &mut SpotAlertSettings) {
    let lang = app.lang();
    let palette = ui.palette();
    let now = jiff::Timestamp::now().as_second();
    let moment = app.alert_moment(now);
    let silence = app.cluster.alerts.engine.silence(settings, moment);
    let text = match silence {
        None => tr(key::ALERTS_SOUNDS_ON, lang).to_string(),
        Some(Silence::Muted) => tr(key::ALERTS_SOUNDS_MUTED, lang).to_string(),
        Some(Silence::QuietHours) => tr(key::ALERTS_SOUNDS_QUIET_HOURS, lang).to_string(),
        Some(Silence::Until(until)) => {
            let local = jiff::Timestamp::from_second(until)
                .unwrap_or_default()
                .to_zoned_datetime(jiff::tz::TimeZone::system());
            Msg::new(key::ALERTS_SOUNDS_MUTED_UNTIL)
                .arg("time", local.strftime("%H:%M"))
                .text(lang)
        }
    };
    let color = if silence.is_some() {
        palette.warning
    } else {
        palette.text_primary
    };
    ui.colored_label(color, text);
    ui.horizontal_wrapped(|ui| {
        let engine = &mut app.cluster.alerts.engine;
        for (name, minutes) in [(key::ALERTS_MUTE_15_MIN, 15), (key::ALERTS_MUTE_1_H, 60)] {
            if ui.button(tr(name, lang)).clicked() {
                settings.muted = false;
                engine.mute_until(Some(now + minutes * 60));
            }
        }
        if ui.button(tr(key::ALERTS_MUTE_ALWAYS, lang)).clicked() {
            settings.muted = true;
            engine.mute_until(None);
        }
        let muted = matches!(silence, Some(Silence::Muted | Silence::Until(_)));
        let unmute = egui::Button::new(tr(key::ALERTS_UNMUTE, lang));
        if ui.add_enabled(muted, unmute).clicked() {
            settings.muted = false;
            engine.mute_until(None);
        }
    })
    .response
    .on_hover_text(tr(key::ALERTS_SILENCE_HINT, lang));
}

/// Przycisk okna alertów w panelu klastra, z liczbą nieprzeczytanych.
pub(crate) fn render_open_button(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let title = tr(key::ALERTS_WINDOW_TITLE, lang);
    let unread = app.cluster.alerts.engine.unread();
    let text = if unread > 0 {
        format!("{title} ({unread})")
    } else {
        title.to_string()
    };
    let button = a11y::named_with(ui.button(text), || {
        if unread > 0 {
            let count = Msg::new(key::ALERTS_UNREAD).arg("count", unread).text(lang);
            format!("{title}, {count}")
        } else {
            title.to_string()
        }
    });
    if button.clicked() {
        app.open_spot_alerts();
    }
}

/// Filtr „tylko użytkownicy LoTW”; `true` po zmianie.
pub(crate) fn render_lotw_filter(app: &mut SpLogApp, ui: &mut egui::Ui) -> bool {
    let (text, _) = app.lotw_list_text();
    let name = tr(key::ALERTS_LOTW_FILTER, app.lang());
    let missing = app.cluster.alerts.lotw.users().is_none();
    let changed = ui
        .checkbox(&mut app.config.cluster_spots.lotw_only, name)
        .on_hover_text(&text)
        .changed();
    // Bez listy filtr niczego nie ukrywa, więc mówi dlaczego.
    if missing && app.config.cluster_spots.lotw_only {
        ui.colored_label(ui.palette().warning, text);
    }
    changed
}

/// Filtr „tylko stacje z eQSL AG”; `true` po zmianie.
pub(crate) fn render_ag_filter(app: &mut SpLogApp, ui: &mut egui::Ui) -> bool {
    let (text, _) = app.ag_list_text();
    let name = tr(key::ALERTS_AG_FILTER, app.lang());
    let changed = ui
        .checkbox(&mut app.config.cluster_spots.eqsl_ag_only, name)
        .on_hover_text(&text)
        .changed();
    // Bez listy filtr niczego nie ukrywa, więc mówi dlaczego.
    if app.config.cluster_spots.eqsl_ag_only && app.cluster.alerts.eqsl_ag.users().is_none() {
        ui.colored_label(ui.palette().warning, text);
    }
    changed
}

/// Spoty ukryte przez filtry LoTW i eQSL AG.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HiddenByLists {
    pub lotw: usize,
    pub eqsl_ag: usize,
}

impl HiddenByLists {
    /// Czy któryś z filtrów ukrywa stację; jeśli tak, liczy ją.
    pub(crate) fn hides(&mut self, app: &SpLogApp, call: &str) -> bool {
        if app.hides_without_lotw(call) {
            self.lotw += 1;
        } else if app.hides_without_ag(call) {
            self.eqsl_ag += 1;
        } else {
            return false;
        }
        true
    }

    /// Ile spotów ukrył który filtr.
    pub(crate) fn label(self, ui: &mut egui::Ui, lang: Language) {
        for (hidden, text) in [
            (self.lotw, key::ALERTS_LOTW_HIDDEN),
            (self.eqsl_ag, key::ALERTS_AG_HIDDEN),
        ] {
            if hidden > 0 {
                let text = Msg::new(text).arg("count", hidden).text(lang);
                let text = egui::RichText::new(text).size(11.0);
                ui.label(text.color(ui.palette().warning));
            }
        }
    }
}

/// Zmiana listy reguł wybrana przyciskiem.
#[derive(Clone, Copy)]
enum RuleCommand {
    Up,
    Down,
    Add,
    Duplicate,
    Delete,
    Undo,
    RestoreStarters,
}

impl RuleCommand {
    const ALL: [Self; 7] = [
        Self::Up,
        Self::Down,
        Self::Add,
        Self::Duplicate,
        Self::Delete,
        Self::Undo,
        Self::RestoreStarters,
    ];

    fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::Up => key::ALERTS_RULE_UP,
                Self::Down => key::ALERTS_RULE_DOWN,
                Self::Add => key::ALERTS_RULE_ADD,
                Self::Duplicate => key::ALERTS_RULE_DUPLICATE,
                Self::Delete => key::ALERTS_RULE_DELETE,
                Self::Undo => key::ALERTS_RULE_UNDO,
                Self::RestoreStarters => key::ALERTS_RULE_RESTORE,
            },
            lang,
        )
    }
}

fn is_possible(command: RuleCommand, app: &SpLogApp, settings: &SpotAlertSettings) -> bool {
    let window = &app.cluster.alerts.window;
    let rules = &settings.rules;
    let selected = rules.get(window.selected);
    let room = settings.has_room();
    match command {
        RuleCommand::Up => selected.is_some() && window.selected > 0,
        RuleCommand::Down => window.selected + 1 < rules.len(),
        RuleCommand::Add => room,
        RuleCommand::Duplicate => room && selected.is_some_and(|rule| rule.known().is_some()),
        RuleCommand::Delete => selected.is_some(),
        RuleCommand::Undo => room && window.removed.is_some(),
        RuleCommand::RestoreStarters => room && settings.clone().restore_starters() > 0,
    }
}

fn run_command(command: RuleCommand, app: &mut SpLogApp, settings: &mut SpotAlertSettings) {
    let lang = app.lang();
    let window = &mut app.cluster.alerts.window;
    let id = settings.free_id();
    let rules = &mut settings.rules;
    match command {
        RuleCommand::Up => {
            rules.swap(window.selected - 1, window.selected);
            window.selected -= 1;
        }
        RuleCommand::Down => {
            rules.swap(window.selected, window.selected + 1);
            window.selected += 1;
        }
        RuleCommand::Add => {
            let rule = AlertRule {
                id,
                name: tr(key::ALERTS_NEW_RULE, lang).to_string(),
                starter: None,
                enabled: true,
                when: AlertConditions::default(),
                action: AlertAction::default(),
            };
            rules.push(rule.into());
            window.selected = rules.len() - 1;
        }
        RuleCommand::Duplicate => {
            if let Some(rule) = rules.get(window.selected).and_then(StoredRule::known) {
                let name = Msg::new(key::ALERTS_COPY_NAME).arg("name", rule.title(lang));
                let copy = AlertRule {
                    id,
                    name: name
                        .text(lang)
                        .chars()
                        .take(crate::core::spot_alert::rule::MAX_NAME_CHARS)
                        .collect(),
                    starter: None,
                    ..rule.clone()
                };
                rules.insert(window.selected + 1, copy.into());
                window.selected += 1;
            }
        }
        RuleCommand::Delete => {
            let rule = rules.remove(window.selected);
            window.removed = Some((window.selected, rule));
            window.selected = window.selected.min(rules.len().saturating_sub(1));
        }
        RuleCommand::Undo => {
            if let Some((index, rule)) = window.removed.take() {
                window.selected = settings.put_back(index, rule);
            }
        }
        RuleCommand::RestoreStarters => {
            settings.restore_starters();
        }
    }
}

fn render_rules(app: &mut SpLogApp, ui: &mut egui::Ui, settings: &mut SpotAlertSettings) {
    let lang = app.lang();
    let palette = ui.palette();
    let last = settings.rules.len().saturating_sub(1);
    app.cluster.alerts.window.selected = app.cluster.alerts.window.selected.min(last);
    egui::ScrollArea::vertical()
        .id_salt("alert_rule_list")
        .max_height(170.0)
        .show(ui, |ui| {
            for index in 0..settings.rules.len() {
                let problem = settings.problem(index);
                let title = settings.rules[index].title(lang);
                ui.horizontal(|ui| {
                    let mut enabled = false;
                    let rule = settings.rules[index].known_mut();
                    let known = rule.is_some();
                    let enabled = rule.map_or(&mut enabled, |rule| &mut rule.enabled);
                    let switch = ui.add_enabled(known, egui::Checkbox::without_text(enabled));
                    a11y::named_with(switch, || {
                        Msg::new(key::ALERTS_RULE_ENABLED)
                            .arg("name", &title)
                            .text(lang)
                    });
                    let selected = app.cluster.alerts.window.selected == index;
                    // Numer odróżnia reguły o tej samej nazwie.
                    let name = format!("{}. {title}", index + 1);
                    if ui.selectable_label(selected, name).clicked() {
                        app.cluster.alerts.window.selected = index;
                    }
                    if problem.is_some() {
                        let text = tr(key::ALERTS_RULE_NOT_WORKING, lang);
                        ui.colored_label(palette.warning, format!("⚠ {text}"));
                    }
                });
            }
        });
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for command in RuleCommand::ALL {
            let button = egui::Button::new(command.name(lang));
            let possible = is_possible(command, app, settings);
            if ui.add_enabled(possible, button).clicked() {
                chosen = Some(command);
            }
        }
    });
    if let Some(command) = chosen {
        run_command(command, app, settings);
    }
    if let Some((_, removed)) = &app.cluster.alerts.window.removed
        && !settings.has_room()
    {
        let text = Msg::new(key::ALERTS_UNDO_NO_ROOM)
            .arg("name", removed.title(lang))
            .arg("count", MAX_RULES);
        ui.colored_label(palette.warning, text.text(lang));
    }
    ui.separator();
    let index = app.cluster.alerts.window.selected;
    if let Some(problem) = settings.problem(index) {
        ui.colored_label(palette.warning, problem_text(problem, lang));
    }
    let Some(rule) = settings
        .rules
        .get_mut(index)
        .and_then(StoredRule::known_mut)
    else {
        return;
    };
    // Nad warunkami, żeby było widać wynik podczas ich zmieniania.
    if rule.problem().is_none() {
        render_preview(app, ui, &rule.when);
        ui.separator();
    }
    let transmitting = app.alert_moment(0).transmitting;
    let drafts = &mut app.cluster.alerts.window.drafts;
    let prefixes = &app.services.prefix_matcher;
    if let Some(sound) = spot_alert_editor::render(ui, rule, drafts, prefixes, transmitting, lang) {
        sounds::play(sound.into());
    }
}

fn render_preview(app: &mut SpLogApp, ui: &mut egui::Ui, when: &AlertConditions) {
    let lang = app.lang();
    let palette = ui.palette();
    let now = jiff::Timestamp::now().as_second();
    ui.strong(tr(key::ALERTS_PREVIEW_TITLE, lang));
    if Condition::Contest.is_set(when) && app.contest_spots().is_none() {
        ui.colored_label(palette.warning, tr(key::ALERTS_CONTEST_HINT, lang));
    }
    for (condition, (text, warning)) in [
        (Condition::Lotw, app.lotw_list_text()),
        (Condition::EqslAg, app.ag_list_text()),
    ] {
        if !condition.is_set(when) {
            continue;
        }
        let color = if warning {
            palette.warning
        } else {
            palette.text_muted
        };
        ui.colored_label(color, text);
    }
    app.update_alert_preview(when, now);
    let preview = &app.cluster.alerts.window.preview;
    ui.label(if preview.pending {
        tr(key::ALERTS_PREVIEW_PENDING, lang).to_string()
    } else {
        Msg::new(key::ALERTS_PREVIEW_COUNT)
            .arg("count", preview.matching)
            .text(lang)
    });
    let mut checked = None;
    ui.horizontal_wrapped(|ui| {
        for spot in preview
            .examples
            .iter()
            .filter_map(|index| app.cluster.spots.get(*index))
        {
            let name = format!("{} {}", spot.dx_call, spot.band);
            if ui.small_button(name).clicked() {
                checked = Some(SpotKey::of(spot));
            }
        }
    });
    if let Some(SpotKey { call, band }) = checked {
        app.cluster.alerts.window.checked_call = call;
        app.cluster.alerts.window.checked_band = Some(band);
    }
    ui.horizontal(|ui| {
        let label = ui.label(tr(key::ALERTS_PREVIEW_CHECK, lang));
        let call = &mut app.cluster.alerts.window.checked_call;
        let edit = egui::TextEdit::singleline(call)
            .id_salt("alert_checked_call")
            .char_limit(20)
            .desired_width(120.0);
        if a11y::labelled(ui.add(edit), &label).changed() {
            app.cluster.alerts.window.checked_band = None;
        }
    });
    let band = app.cluster.alerts.window.checked_band.as_deref();
    let call = app.cluster.alerts.window.checked_call.trim().to_string();
    if call.is_empty() {
        return;
    }
    let listed = app.cluster.spots.iter();
    let Some(spot) = listed
        .filter(|spot| band.is_none_or(|band| spot.band.trim().eq_ignore_ascii_case(band)))
        .find(|spot| spot.dx_call.trim().eq_ignore_ascii_case(&call))
        .cloned()
    else {
        ui.colored_label(palette.text_muted, tr(key::ALERTS_PREVIEW_NOT_LISTED, lang));
        return;
    };
    let unmet = app.unmet_conditions(when, &spot, now);
    let station = format!(
        "{} · {} · {:.1} kHz",
        spot.dx_call, spot.band, spot.frequency_khz
    );
    let result = if unmet.is_empty() {
        key::ALERTS_PREVIEW_MATCHES
    } else {
        key::ALERTS_PREVIEW_NO_MATCH
    };
    ui.label(Msg::new(result).arg("station", station).text(lang));
    for condition in Condition::ALL {
        let failed = unmet.contains(&condition);
        if !failed && !condition.is_set(when) {
            continue;
        }
        let name = condition_name(condition, lang);
        let (color, text) = if failed {
            let state = tr(key::ALERTS_PREVIEW_UNMET, lang);
            (palette.warning, format!("✗ {name}: {state}"))
        } else {
            let state = tr(key::ALERTS_PREVIEW_MET, lang);
            (palette.success, format!("✓ {name}: {state}"))
        };
        ui.colored_label(color, text);
    }
}

/// Reguły alertu i ich warunki: dlaczego alert się pojawił.
fn why_text(record: &AlertRecord, lang: Language) -> String {
    let rules = record.rule_names.iter().zip(&record.why);
    let rules = rules.map(|(rule, why)| {
        let why = why.iter().map(|condition| condition_name(*condition, lang));
        format!("{rule} ({})", why.collect::<Vec<_>>().join(", "))
    });
    rules.collect::<Vec<_>>().join("; ")
}

/// Historia od najnowszego alertu. Zwraca spot, do którego operator chce się dostroić.
fn render_history(app: &mut SpLogApp, ui: &mut egui::Ui) -> Option<DxSpot> {
    let lang = app.lang();
    let palette = ui.palette();
    app.cluster.alerts.engine.mark_read();
    let count = app.cluster.alerts.engine.history().len();
    ui.horizontal(|ui| {
        let clear = egui::Button::new(tr(key::ALERTS_HISTORY_CLEAR, lang));
        if ui.add_enabled(count > 0, clear).clicked() {
            app.cluster.alerts.engine.clear_history();
        }
        let hint = Msg::new(key::ALERTS_HISTORY_HINT)
            .arg("count", crate::core::spot_alert::engine::HISTORY_LIMIT)
            .text(lang);
        ui.label(egui::RichText::new(hint).small().color(palette.text_muted));
    });
    let count = app.cluster.alerts.engine.history().len();
    if count == 0 {
        ui.colored_label(palette.text_muted, tr(key::ALERTS_HISTORY_EMPTY, lang));
        return None;
    }
    let mut tune = None;
    // Dwa wiersze tekstu: stacja i powód.
    let row_height = ui.spacing().interact_size.y + ui.text_style_height(&egui::TextStyle::Small);
    egui::ScrollArea::vertical()
        .id_salt("alert_history")
        .auto_shrink([false, false])
        .show_rows(ui, row_height + 4.0, count, |ui, rows| {
            for row in rows {
                let history = app.cluster.alerts.engine.history();
                let Some(record) = history.get(count - 1 - row).cloned() else {
                    continue;
                };
                ui.push_id(record.number, |ui| {
                    if render_record(app, ui, &record) {
                        tune = Some(app.current_spot(&record).unwrap_or(record.spot));
                    }
                });
            }
        });
    tune
}

impl SpLogApp {
    /// Spot z listy, którego dotyczył alert: ta sama stacja na tym samym paśmie.
    fn current_spot(&self, record: &AlertRecord) -> Option<DxSpot> {
        let mut listed = self.cluster.spots.iter();
        let same =
            |spot: &&DxSpot| spot.dx_call == record.spot.dx_call && spot.band == record.spot.band;
        listed.find(same).cloned()
    }
}

/// Wpis historii; `true` po kliknięciu znaku.
fn render_record(app: &mut SpLogApp, ui: &mut egui::Ui, record: &AlertRecord) -> bool {
    let lang = app.lang();
    let palette = ui.palette();
    let listed = app.current_spot(record);
    let expired = listed.is_none();
    let spot = listed.unwrap_or_else(|| record.spot.clone());
    let rating = app.spot_rating(&spot);
    let worked = rating.assessment.need == SpotNeed::Worked;
    let time = jiff::Timestamp::from_second(record.at).unwrap_or_default();
    let mark = crate::gui::app::record_mark(record);
    let mut clicked = false;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.horizontal(|ui| {
            ui.label(format!("{}Z", time.strftime("%H:%M")));
            let call = egui::RichText::new(&record.spot.dx_call).strong();
            let call = a11y::named_with(ui.button(call), || {
                Msg::new(key::ALERTS_HISTORY_TUNE)
                    .arg("call", &spot.dx_call)
                    .arg("freq", format!("{:.1}", spot.frequency_khz))
                    .text(lang)
            });
            clicked = call
                .on_hover_text(tr(key::CLUSTER_TUNE_TOOLTIP, lang))
                .clicked();
            ui.label(format!(
                "{:.1} kHz · {}",
                record.spot.frequency_khz, record.spot.band
            ));
            ui.colored_label(mark.color(&palette), mark.label(lang));
            for (shown, text) in [
                (expired, key::ALERTS_HISTORY_EXPIRED),
                (worked, key::ALERTS_HISTORY_WORKED),
            ] {
                if shown {
                    ui.colored_label(palette.text_muted, format!("[{}]", tr(text, lang)));
                }
            }
        });
        let by = &record.reporter.call;
        let why = format!("{} · {by}", why_text(record, lang));
        let why = egui::RichText::new(why).small().color(palette.text_muted);
        ui.add(egui::Label::new(why).truncate());
    });
    clicked
}

/// Minuta doby jako `GG:MM`.
fn minute_of_day(ui: &mut egui::Ui, minute: &mut u16) -> egui::Response {
    ui.add(
        egui::DragValue::new(minute)
            .range(0..=24 * 60 - 1)
            .speed(5)
            .custom_formatter(|value, _| {
                let minute = value as u16;
                format!("{:02}:{:02}", minute / 60, minute % 60)
            })
            .custom_parser(|text| {
                let (hours, minutes) = text.trim().split_once(':').unwrap_or((text.trim(), "0"));
                let hours = hours.parse::<u16>().ok().filter(|hours| *hours < 24)?;
                let minutes = minutes
                    .parse::<u16>()
                    .ok()
                    .filter(|minutes| *minutes < 60)?;
                Some(f64::from(hours * 60 + minutes))
            }),
    )
}

fn render_limits(app: &SpLogApp, ui: &mut egui::Ui, settings: &mut SpotAlertSettings) {
    let lang = app.lang();
    let palette = ui.palette();
    let quiet = &mut settings.quiet_hours;
    ui.checkbox(&mut quiet.enabled, tr(key::ALERTS_QUIET_HOURS, lang));
    ui.horizontal(|ui| {
        for (name, minute) in [
            (key::ALERTS_QUIET_FROM, &mut quiet.from),
            (key::ALERTS_QUIET_TO, &mut quiet.to),
        ] {
            let label = ui.label(tr(name, lang));
            a11y::labelled(minute_of_day(ui, minute), &label);
        }
    });
    let hint = |ui: &mut egui::Ui, text| {
        ui.label(
            egui::RichText::new(tr(text, lang))
                .small()
                .color(palette.text_muted),
        );
    };
    hint(ui, key::ALERTS_SILENCE_HINT);
    ui.separator();
    for (name, limit) in [
        (key::ALERTS_MAX_SOUNDS, &mut settings.max_sounds),
        (key::ALERTS_MAX_TOASTS, &mut settings.max_toasts),
    ] {
        ui.horizontal(|ui| {
            let label = ui.label(tr(name, lang));
            a11y::labelled(
                ui.add(egui::DragValue::new(limit).range(RATE_RANGE)),
                &label,
            );
        });
    }
    hint(ui, key::ALERTS_LIMITS_HINT);
    ui.separator();
    for (text, warning) in [app.lotw_list_text(), app.ag_list_text()] {
        let color = if warning {
            palette.warning
        } else {
            palette.text_primary
        };
        ui.colored_label(color, text);
    }
}
