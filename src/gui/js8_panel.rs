// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno JS8Call (`v1.6.0` #4, `4A`): stan, słyszane stacje, wiadomości i pisanie. Program nadaje
//! przez JS8Call tylko po zgodzie w ustawieniach i tylko z przycisku tego okna.

use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::digital::js8_action::Outcome;
use crate::digital::js8_inbox::{Audience, Item};
use crate::digital::js8_protocol::Js8Command;
use crate::digital::js8_settings::MAX_TEMPLATES;
use crate::digital::js8_text::{self, QuickReply, ReplyFacts, TextProblem};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::callers_panel::{place_text, short_age};
use crate::gui::state::Tile;
use crate::gui::state::spot_mark::SpotMark;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Co operator kliknął.
enum Action {
    Fill(String),
    Send(String),
    Heartbeat,
    Halt,
    Answer(String),
    Body(String),
    SaveTemplate,
    RemoveTemplate(usize),
}

pub fn render_js8_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let window = egui::Window::new(app.tile_title(Tile::Js8Call.id()))
        .id(egui::Id::new("js8call_window"))
        .default_size([760.0, 520.0])
        .resizable(true);
    app.show_module_window(ctx, Tile::Js8Call, window, render_js8_body);
}

pub fn render_js8_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let now = app.feeds.clock.now().unix;
    let mut action = None;
    render_state(app, ui, lang, &mut action);
    ui.separator();
    render_compose(app, ui, lang, &mut action);
    ui.separator();
    // Nieprzeczytane tylko z tych, które operator właśnie widzi.
    egui::ScrollArea::both()
        .id_salt("js8_lists")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            render_messages(app, ui, now, lang, &mut action);
            ui.separator();
            render_stations(app, ui, now, lang, &mut action);
        });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));

    match action {
        Some(Action::Fill(text)) => app.fill_js8(text),
        Some(Action::Send(text)) => app.send_js8(text),
        Some(Action::Heartbeat) => app.heartbeat_js8(),
        Some(Action::Halt) => app.halt_js8(),
        Some(Action::Answer(call)) => app.digital.js8.to = call,
        Some(Action::Body(body)) => app.digital.js8.body = body,
        Some(Action::SaveTemplate) => {
            let body = js8_text::normalized(&app.digital.js8.body);
            let templates = &mut app.config.js8.templates;
            if !body.is_empty() && !templates.contains(&body) {
                templates.push(body);
                templates.truncate(MAX_TEMPLATES);
                app.save_station_config();
            }
        }
        Some(Action::RemoveTemplate(index)) => {
            app.config.js8.templates.remove(index);
            app.save_station_config();
        }
        None => {}
    }
}

/// Stan połączenia, nadawanie, automaty JS8Call i zatrzymanie.
fn render_state(app: &SpLogApp, ui: &mut egui::Ui, lang: Language, action: &mut Option<Action>) {
    let palette = ui.palette();
    let state = &app.digital.js8;
    if !app.digital.js8call_enabled {
        ui.colored_label(palette.warning, tr(key::JS8_INTEGRATION_OFF, lang));
        return;
    }
    ui.label(app.digital.js8call_status_text(lang));
    let connected = app.digital.js8call_state.connected;
    if !connected {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let (text, color) = match state.transmits {
            Some(true) => (key::JS8_TRANSMITS, palette.danger),
            Some(false) => (key::JS8_RECEIVES, palette.success),
            None => (key::JS8_TX_UNKNOWN, palette.text_muted),
        };
        ui.colored_label(color, tr(text, lang));
        if ui
            .button(tr(key::JS8_HALT, lang))
            .on_hover_text(tr(key::JS8_HALT_HINT, lang))
            .clicked()
        {
            *action = Some(Action::Halt);
        }
        let refusal = app.js8_refusal();
        let refusal = refusal.or_else(|| {
            let supported = app.js8_heartbeat_supported();
            (!supported).then(|| tr(key::JS8_NO_HEARTBEAT, lang).to_string())
        });
        let button = egui::Button::new(tr(key::JS8_HEARTBEAT, lang));
        let button = ui
            .add_enabled(refusal.is_none(), button)
            .on_hover_text(tr(key::JS8_HEARTBEAT_HINT, lang))
            .on_disabled_hover_text(refusal.unwrap_or_default());
        if a11y::clicked_once(&button) {
            *action = Some(Action::Heartbeat);
        }
    });
    let config = state.config.clone().unwrap_or_default();
    let on_off = |value: Option<bool>| {
        let text = match value {
            Some(true) => key::JS8_ON,
            Some(false) => key::JS8_OFF,
            None => key::JS8_UNKNOWN,
        };
        tr(text, lang)
    };
    let automatic = Msg::new(key::JS8_AUTOMATIC)
        .arg("reply", on_off(config.auto_reply))
        .arg("heartbeat", on_off(config.heartbeat_repeats))
        .arg("ack", on_off(config.heartbeat_acks));
    ui.label(automatic.text(lang))
        .on_hover_text(tr(key::JS8_AUTOMATIC_HINT, lang));
}

/// Dlaczego wiadomości nie da się złożyć.
fn problem_text(problem: &TextProblem, lang: Language) -> String {
    match problem {
        TextProblem::NoAddressee => tr(key::JS8_NO_ADDRESSEE, lang).to_string(),
        TextProblem::Empty => tr(key::JS8_EMPTY, lang).to_string(),
        TextProblem::TooLong => Msg::new(key::JS8_TOO_LONG)
            .arg("max", js8_text::MAX_BODY)
            .text(lang),
        TextProblem::Unsupported(signs) => {
            let signs: Vec<String> = signs.iter().map(char::to_string).collect();
            let text = Msg::new(key::JS8_UNSUPPORTED).arg("signs", signs.join(" "));
            text.text(lang)
        }
    }
}

/// Co stało się z ostatnim działaniem.
pub(crate) fn outcome_text(command: &Js8Command, outcome: &Outcome, lang: Language) -> String {
    let text = |key: Key| tr(key, lang).to_string();
    match outcome {
        Outcome::Waiting => text(key::JS8_WAITING),
        Outcome::Filled => text(key::JS8_FILLED),
        Outcome::Occupied(content) if content.is_empty() => text(key::JS8_NOT_FILLED),
        Outcome::Occupied(content) => {
            let occupied = Msg::new(key::JS8_OCCUPIED).arg("text", content);
            occupied.text(lang)
        }
        Outcome::InBox => text(key::JS8_IN_BOX),
        Outcome::Queued => text(key::JS8_QUEUED),
        Outcome::Transmitting => text(key::JS8_STARTED),
        Outcome::HeartbeatPassed => text(key::JS8_HEARTBEAT_PASSED),
        Outcome::HaltPassed => text(key::JS8_HALT_PASSED),
        Outcome::Halted => text(key::JS8_HALTED),
        Outcome::StillTransmits => text(key::JS8_STILL_TRANSMITS),
        Outcome::NotSent => text(key::JS8_NOT_SENT),
        Outcome::NotLocal => text(key::JS8_NOT_LOCAL),
        Outcome::Unknown if command.transmits() => text(key::JS8_MAYBE_SENT),
        Outcome::Unknown => text(key::JS8_MAYBE_PASSED),
        Outcome::NoAnswer => text(key::JS8_NO_ANSWER),
    }
}

/// Adresat, treść, podgląd i przyciski.
fn render_compose(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: Language,
    action: &mut Option<Action>,
) {
    let palette = ui.palette();
    let state = &mut app.digital.js8;
    ui.horizontal_wrapped(|ui| {
        let to = ui.label(tr(key::JS8_TO, lang));
        let field = egui::TextEdit::singleline(&mut state.to)
            .desired_width(110.0)
            .char_limit(15);
        ui.add(field).labelled_by(to.id);
        let body = ui.label(tr(key::JS8_TEXT, lang));
        let field = egui::TextEdit::singleline(&mut state.body)
            .desired_width(360.0)
            .char_limit(js8_text::MAX_BODY * 2);
        ui.add(field).labelled_by(body.id);
    });
    let heard = state.inbox.stations().iter();
    let to = state.to.trim().to_uppercase();
    let snr = heard.filter(|heard| heard.call == to).find_map(|h| h.snr);
    let facts = ReplyFacts {
        snr,
        info: &state.info,
        status: &state.status,
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(key::JS8_REPLIES, lang));
        for reply in QuickReply::ALL {
            let body = js8_text::quick_body(reply, facts);
            let missing = match reply {
                QuickReply::Snr => key::JS8_NO_REPORT,
                _ => key::JS8_NO_OWN_TEXT,
            };
            let button = ui
                .add_enabled(body.is_some(), egui::Button::new(reply.command()))
                .on_disabled_hover_text(tr(missing, lang));
            if button.clicked() {
                *action = body.map(Action::Body);
            }
        }
        for (index, template) in app.config.js8.templates.iter().enumerate() {
            let text: String = template.chars().take(20).collect();
            let button = ui.button(text).on_hover_text(template);
            button.context_menu(|ui| {
                if ui.button(tr(key::JS8_TEMPLATE_REMOVE, lang)).clicked() {
                    *action = Some(Action::RemoveTemplate(index));
                    ui.close();
                }
            });
            if button.clicked() {
                *action = Some(Action::Body(template.clone()));
            }
        }
        let room = app.config.js8.templates.len() < MAX_TEMPLATES;
        let save = egui::Button::new(tr(key::JS8_TEMPLATE_SAVE, lang));
        let save = ui
            .add_enabled(room, save)
            .on_hover_text(tr(key::JS8_TEMPLATE_HINT, lang));
        if save.clicked() {
            *action = Some(Action::SaveTemplate);
        }
    });

    let message = js8_text::message(&app.digital.js8.to, &app.digital.js8.body);
    match &message {
        Ok(text) => {
            let preview = Msg::new(key::JS8_PREVIEW).arg("text", text).text(lang);
            ui.label(egui::RichText::new(preview).monospace());
        }
        Err(problem @ TextProblem::Unsupported(_)) => {
            ui.colored_label(palette.warning, problem_text(problem, lang));
        }
        Err(problem) => {
            ui.colored_label(palette.text_muted, problem_text(problem, lang));
        }
    }
    let connected = app.digital.js8call_state.connected;
    let refusal = app.js8_refusal();
    ui.horizontal_wrapped(|ui| {
        let why = match &message {
            Err(problem) => problem_text(problem, lang),
            Ok(_) => tr(key::JS8_NOT_CONNECTED, lang).to_string(),
        };
        let fill = egui::Button::new(tr(key::JS8_FILL, lang));
        let fill = ui
            .add_enabled(connected && message.is_ok(), fill)
            .on_hover_text(tr(key::JS8_FILL_HINT, lang))
            .on_disabled_hover_text(&why);
        if fill.clicked() {
            *action = message.clone().ok().map(Action::Fill);
        }
        let send = egui::Button::new(tr(key::JS8_SEND, lang));
        let ready = refusal.is_none() && message.is_ok();
        let send = ui
            .add_enabled(ready, send)
            .on_hover_text(tr(key::JS8_SEND_HINT, lang))
            .on_disabled_hover_text(refusal.as_deref().unwrap_or(&why));
        if a11y::clicked_once(&send) {
            *action = message.ok().map(Action::Send);
        }
    });
    if let Some(done) = &app.digital.js8.action {
        let color = if done.outcome.is_problem() {
            palette.warning
        } else {
            palette.text_muted
        };
        ui.colored_label(color, outcome_text(&done.command, &done.outcome, lang));
    }
}

const AUDIENCES: [(Option<Audience>, Key); 4] = [
    (None, key::JS8_ALL),
    (Some(Audience::Me), key::JS8_TO_ME),
    (Some(Audience::MyGroup), key::JS8_TO_GROUPS),
    (Some(Audience::Other), key::JS8_TO_OTHERS),
];

const fn audience_name(audience: Audience) -> Key {
    match audience {
        Audience::Me => key::JS8_TO_ME,
        Audience::MyGroup => key::JS8_TO_GROUPS,
        Audience::Other => key::JS8_TO_OTHERS,
    }
}

fn message_text(item: &Item, lang: Language) -> String {
    let message = &item.message;
    let mut text = format!("{} {}", message.command, message.text);
    if message.cut {
        text.push('…');
    }
    if !message.complete {
        text.push(' ');
        text.push_str(tr(key::JS8_INCOMPLETE, lang));
    }
    text.trim().to_string()
}

fn render_messages(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    now: i64,
    lang: Language,
    action: &mut Option<Action>,
) {
    let palette = ui.palette();
    let state = &mut app.digital.js8;
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr(key::JS8_MESSAGES, lang));
        for (audience, name) in AUDIENCES {
            let count = state.inbox.items().iter();
            let count = count.filter(|item| audience.is_none_or(|a| a == item.audience));
            let text = format!("{} ({})", tr(name, lang), count.count());
            ui.selectable_value(&mut state.audience, audience, text);
        }
        if ui.button(tr(key::JS8_CLEAR, lang)).clicked() {
            state.inbox.clear();
        }
    });
    let shown = state.audience;
    let items = state.inbox.items().iter();
    let items: Vec<&Item> = items
        .filter(|item| shown.is_none_or(|audience| audience == item.audience))
        .collect();
    if items.is_empty() {
        ui.colored_label(palette.text_muted, tr(key::JS8_NO_MESSAGES, lang));
    }
    let grid = egui::Grid::new("js8_messages").striped(true).num_columns(7);
    grid.show(ui, |ui| {
        for item in items {
            let message = &item.message;
            // Nieprzeczytana jest oznaczona znakiem i słowem, a nie samym kolorem.
            if item.read {
                ui.label(" ");
            } else {
                a11y::named(ui.strong("●"), tr(key::JS8_UNREAD, lang));
            }
            ui.label(short_age(now - message.at));
            let answer = ui.push_id(item.number, |ui| ui.button(&message.from));
            let hint = tr(key::JS8_ANSWER_HINT, lang);
            if answer.inner.on_hover_text(hint).clicked() {
                *action = Some(Action::Answer(message.from.clone()));
            }
            ui.label(&message.to)
                .on_hover_text(tr(audience_name(item.audience), lang));
            let snr = message.snr.map(|snr| format!("{snr:+} dB"));
            ui.label(snr.unwrap_or_default());
            ui.label(message_text(item, lang));
            ui.end_row();
        }
    });
    // Operator widzi te, które filtr pokazuje.
    if shown.is_none_or(|audience| audience == Audience::Me) {
        state.inbox.mark_read();
    }
}

fn render_stations(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    now: i64,
    lang: Language,
    action: &mut Option<Action>,
) {
    let palette = ui.palette();
    ui.strong(tr(key::JS8_STATIONS, lang));
    let state = &app.digital.js8;
    if state.inbox.stations().is_empty() {
        ui.colored_label(palette.text_muted, tr(key::JS8_NO_STATIONS, lang));
        return;
    }
    let grid = egui::Grid::new("js8_stations").striped(true).num_columns(8);
    grid.show(ui, |ui| {
        for heard in state.inbox.stations() {
            let facts = state.facts.get(&heard.call);
            let mark = facts.map(|facts| facts.rating.mark());
            let suffix = mark.map(SpotMark::suffix).unwrap_or_default();
            let call = ui.push_id(&heard.call, |ui| {
                ui.button(format!("{}{suffix}", heard.call))
            });
            if call
                .inner
                .on_hover_text(tr(key::JS8_ANSWER_HINT, lang))
                .clicked()
            {
                *action = Some(Action::Answer(heard.call.clone()));
            }
            ui.label(short_age(now - heard.at));
            ui.label(
                heard
                    .snr
                    .map(|snr| format!("{snr:+} dB"))
                    .unwrap_or_default(),
            );
            #[allow(clippy::cast_precision_loss)]
            let mhz = heard.freq_hz as f64 / 1e6;
            ui.label(if heard.freq_hz == 0 {
                String::new()
            } else {
                format!("{mhz:.4} MHz")
            });
            ui.label(heard.grid.as_deref().unwrap_or_default());
            let place = facts.and_then(|facts| facts.place);
            let distance = place.map(|place| place_text(app, place, lang));
            let distance = distance.unwrap_or_default();
            ui.label(distance);
            let country = facts.and_then(|facts| facts.country.as_deref());
            ui.label(country.unwrap_or_default());
            ui.end_row();
        }
    });
}

/// Ustawienia okna JS8Call: zgoda na nadawanie, alert, spoty i grupy.
pub(crate) fn settings(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let before = app.config.js8.clone();
    let settings = &mut app.config.js8;
    ui.checkbox(&mut settings.send, tr(key::JS8_ALLOW_SEND, lang));
    ui.colored_label(palette.warning, tr(key::JS8_ALLOW_SEND_WARNING, lang));
    ui.checkbox(&mut settings.alert, tr(key::JS8_ALERT, lang));
    ui.checkbox(&mut settings.spots, tr(key::JS8_SPOTS, lang));
    let draft = &mut app.digital.js8.groups_draft;
    let text = draft.get_or_insert_with(|| settings.groups.join(" "));
    ui.horizontal(|ui| {
        let label = ui.label(tr(key::JS8_GROUPS, lang));
        let field = egui::TextEdit::singleline(text).char_limit(300);
        let field = ui.add(field).labelled_by(label.id);
        field.on_hover_text(tr(key::JS8_GROUPS_HINT, lang));
    });
    let groups = text.split([' ', ',']).map(str::trim);
    let groups = groups.filter(|group| !group.is_empty());
    settings.groups = groups.map(str::to_uppercase).take(50).collect();
    if app.config.js8 != before {
        app.save_station_config();
        let now = app.feeds.clock.now().unix;
        app.apply_cluster_spot_settings(now);
    }
}
