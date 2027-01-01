// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno dekodów WSJT-X / JTDX: stan połączenia, lista dekodów z oceną stacji,
//! odpowiedź na CQ i ustawienia nasłuchu (STAGE-V140-S8).

use crate::core::i18n::{Language as Lang, Msg, key, tr};
use crate::digital::wsjtx::{SpecialOperation, WsjtxMark, WsjtxSettings, WsjtxStatus};
use crate::digital::wsjtx_effect::ReplyOutcome;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_wsjtx::reply_text;
use crate::gui::state::callers::WsjtxView;
use crate::gui::state::digital::{WsjtxDecodeRow, WsjtxLinkState};
use crate::gui::state::foreign_qso::ForeignQsos;
use crate::gui::state::{SpotBadgeKind, Tile};
use crate::gui::theme::{Palette, ThemeExt};
use eframe::egui;

/// Akcja wybrana w oknie, wykonywana po jego narysowaniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsjtxWindowAction {
    /// Numer dekodu ([`WsjtxDecodeRow::number`]).
    Reply(u64),
    /// Zatrzymanie nadawania w tej instancji; `finish` pozwala dokończyć komunikat.
    Halt {
        id: String,
        finish: bool,
    },
    ClearDecodes,
    ApplySettings(WsjtxSettings),
    /// Odpowiedź na pytanie o program z innego komputera.
    Source {
        address: std::net::IpAddr,
        accept: bool,
    },
}

/// Symbol i nazwa statusu, jak na spotach klastra.
fn mark_label(mark: WsjtxMark, lang: Lang) -> String {
    let kind = match mark {
        WsjtxMark::NewDxcc => SpotBadgeKind::NewDxcc,
        WsjtxMark::NewBand => SpotBadgeKind::NewBand,
        WsjtxMark::NewMode => SpotBadgeKind::NewMode,
        WsjtxMark::NewSlot => SpotBadgeKind::NewSlot,
        WsjtxMark::WorkedBefore => SpotBadgeKind::Worked,
        WsjtxMark::Unconfirmed => SpotBadgeKind::Unconfirmed,
        WsjtxMark::Other => return String::new(),
    };
    kind.label(lang)
}

fn mark_color(mark: WsjtxMark, palette: &Palette) -> egui::Color32 {
    match mark {
        WsjtxMark::NewDxcc => palette.danger,
        WsjtxMark::NewBand => palette.warning,
        WsjtxMark::WorkedBefore => palette.text_muted,
        WsjtxMark::NewMode => SpotBadgeKind::NewMode.color(palette),
        WsjtxMark::NewSlot => SpotBadgeKind::NewSlot.color(palette),
        WsjtxMark::Unconfirmed => SpotBadgeKind::Unconfirmed.color(palette),
        WsjtxMark::Other => palette.text_primary,
    }
}

fn render_link_status(
    ui: &mut egui::Ui,
    state: &mut WsjtxLinkState,
    port: u16,
    lang: Lang,
    actions: &mut Vec<WsjtxWindowAction>,
) {
    let palette = ui.palette();
    if state.is_listening() {
        ui.colored_label(
            palette.success,
            Msg::new(key::WSJTX_LISTENING).arg("port", port).text(lang),
        );
        if state.clients.is_empty() {
            ui.colored_label(palette.text_muted, tr(key::WSJTX_NO_CLIENTS, lang));
        }
    } else {
        ui.colored_label(palette.text_muted, tr(key::WSJTX_NOT_LISTENING, lang));
    }
    let several = state.clients.len() > 1;
    for (id, status) in &state.clients {
        ui.push_id(id, |ui| {
            ui.horizontal_wrapped(|ui| {
                let text = instance_text(status, lang);
                if several {
                    // Wybrana instancja dostaje zatrzymanie z palety i skrótu.
                    let selected = state.selected.as_ref() == Some(id);
                    let label = ui
                        .selectable_label(selected, text)
                        .on_hover_text(tr(key::WSJTX_SELECT_HINT, lang));
                    if label.clicked() {
                        state.selected = (!selected).then(|| id.clone());
                    }
                } else {
                    ui.label(text);
                }
                for (finish, label, hint) in [
                    (false, key::WSJTX_HALT, key::WSJTX_HALT_HINT),
                    (true, key::WSJTX_FINISH, key::WSJTX_FINISH_HINT),
                ] {
                    let button = ui
                        .small_button(tr(label, lang))
                        .on_hover_text(tr(hint, lang));
                    let button = a11y::named_with(button, || format!("{}, {id}", tr(label, lang)));
                    if button.clicked() {
                        actions.push(WsjtxWindowAction::Halt {
                            id: id.clone(),
                            finish,
                        });
                    }
                }
            });
        });
    }
    if let Some(reply) = &state.reply {
        let (color, sign) = match reply.outcome {
            ReplyOutcome::Waiting => (palette.text_muted, "…"),
            ReplyOutcome::Accepted | ReplyOutcome::Transmitting => (palette.success, "✔"),
            ReplyOutcome::SetOnly | ReplyOutcome::NoReaction => (palette.warning, "⚠"),
        };
        ui.colored_label(color, format!("{sign} {}", reply_text(reply, lang)));
    }
}

/// Programy z innych komputerów, których pakiety są pomijane do decyzji operatora.
fn render_strangers(
    ui: &mut egui::Ui,
    foreign: &ForeignQsos,
    lang: Lang,
    actions: &mut Vec<WsjtxWindowAction>,
) {
    if let Some(lost) = &foreign.not_added {
        ui.colored_label(ui.palette().warning, format!("⚠ {}", lost.msg().text(lang)));
    }
    for source in &foreign.sources {
        let address = source.address;
        ui.horizontal_wrapped(|ui| {
            let text = Msg::new(key::WSJTX_STRANGER)
                .arg("program", &source.name)
                .arg("address", address);
            ui.colored_label(ui.palette().warning, format!("⚠ {}", text.text(lang)));
            for (label, accept) in [
                (key::FOREIGN_QSO_ACCEPT, true),
                (key::FOREIGN_QSO_REFUSE, false),
            ] {
                let label = tr(label, lang);
                let button =
                    a11y::named_with(ui.small_button(label), || format!("{label}, {address}"));
                if button.clicked() {
                    actions.push(WsjtxWindowAction::Source { address, accept });
                }
            }
        });
    }
}

/// Nazwa instancji, emisja, stan nadawania i rodzaj zawodów.
fn instance_text(status: &WsjtxStatus, lang: Lang) -> String {
    let mut parts = vec![status.id.clone()];
    if !status.mode.is_empty() {
        parts.push(status.mode.clone());
    }
    if status.tx_unknown {
        parts.push(tr(key::WSJTX_TX_UNKNOWN, lang).to_string());
    } else if status.transmitting {
        parts.push(tr(key::WSJTX_TRANSMITTING, lang).to_string());
    } else if status.tx_enabled {
        parts.push(tr(key::WSJTX_TX_ENABLED, lang).to_string());
    } else if status.decoding {
        parts.push(tr(key::WSJTX_DECODING, lang).to_string());
    }
    if status.tx_watchdog {
        parts.push(tr(key::WSJTX_WATCHDOG, lang).to_string());
    }
    let special = match status.special {
        None | Some(SpecialOperation::None | SpecialOperation::Other(_)) => "",
        Some(SpecialOperation::NaVhf) => "NA VHF",
        Some(SpecialOperation::EuVhf) => "EU VHF",
        Some(SpecialOperation::FieldDay) => "Field Day",
        Some(SpecialOperation::RttyRoundup) => "RTTY RU",
        Some(SpecialOperation::WwDigi) => "WW DIGI",
        Some(SpecialOperation::Fox) => "Fox",
        Some(SpecialOperation::Hound) => "Hound",
        Some(SpecialOperation::ArrlDigi) => "ARRL Digi",
    };
    if !special.is_empty() {
        parts.push(special.to_string());
    }
    parts.join(" · ")
}

/// Ustawienia nasłuchu; zwraca `true` po kliknięciu „Zastosuj”.
fn render_settings(ui: &mut egui::Ui, draft: &mut WsjtxSettings, lang: Lang) -> bool {
    ui.checkbox(&mut draft.enabled, tr(key::WSJTX_ENABLED, lang));
    egui::Grid::new("wsjtx_settings_grid")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label(tr(key::WSJTX_PORT, lang));
            ui.add(egui::DragValue::new(&mut draft.port).range(1024..=65535));
            ui.end_row();
            ui.label(tr(key::WSJTX_MULTICAST, lang));
            ui.add(
                egui::TextEdit::singleline(&mut draft.multicast_group)
                    .hint_text(tr(key::WSJTX_MULTICAST_HINT, lang))
                    .desired_width(160.0),
            );
            ui.end_row();
            let label = ui.label(tr(key::WSJTX_SOURCES, lang));
            ui.add(
                egui::TextEdit::singleline(&mut draft.sources)
                    .hint_text("192.168.1.5")
                    .desired_width(160.0),
            )
            .labelled_by(label.id)
            .on_hover_text(tr(key::WSJTX_SOURCES_HINT, lang));
            ui.end_row();
        });
    let (_, unreadable) = crate::digital::qso_source::listed(&draft.sources);
    if !unreadable.is_empty() {
        let text = Msg::new(key::WSJTX_SOURCES_UNREADABLE).arg("list", unreadable.join(", "));
        ui.colored_label(ui.palette().warning, format!("⚠ {}", text.text(lang)));
    }
    ui.checkbox(&mut draft.highlight, tr(key::WSJTX_HIGHLIGHT, lang));
    ui.button(tr(key::WSJTX_APPLY, lang)).clicked()
}

fn render_decodes(
    ui: &mut egui::Ui,
    state: &mut WsjtxLinkState,
    lang: Lang,
    actions: &mut Vec<WsjtxWindowAction>,
) {
    let palette = ui.palette();
    // Lista stoi, gdy operator ją wskazuje albo trzyma wciśnięty przycisk: nowy dekod nie
    // podstawia pod wskaźnik innej stacji.
    let pointed = state
        .area
        .is_some_and(|area| ui.rect_contains_pointer(area));
    let pressed = ui.input(|input| input.pointer.any_down());
    if pointed || (pressed && state.held.is_some()) {
        if state.held.is_none() {
            state.held = Some(state.decodes.iter().cloned().collect());
        }
    } else {
        state.held = None;
    }
    let newest = state.decodes.front().map(|row| row.number);
    let rows: Vec<&WsjtxDecodeRow> = match &state.held {
        Some(held) => held.iter().collect(),
        None => state.decodes.iter().collect(),
    };
    let waiting = newest > rows.first().map(|row| row.number);
    // Miejsce na zdanie jest zawsze, żeby lista pod wskaźnikiem nie drgnęła.
    let text = if waiting {
        tr(key::WSJTX_LIST_HELD, lang)
    } else {
        ""
    };
    ui.label(egui::RichText::new(text).small().color(palette.warning));
    let rows: Vec<&WsjtxDecodeRow> = rows
        .into_iter()
        .filter(|row| !state.only_cq || row.decode.cq_caller().is_some())
        .collect();
    if rows.is_empty() {
        state.area = None;
        ui.colored_label(palette.text_muted, tr(key::WSJTX_NO_DECODES, lang));
        return;
    }
    let drawn = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("wsjtx_decodes_grid")
                .striped(true)
                .num_columns(7)
                .show(ui, |ui| {
                    for header in ["UTC", "SNR", "DT", "DF"] {
                        ui.strong(header);
                    }
                    ui.strong(tr(key::WSJTX_COL_MESSAGE, lang));
                    ui.strong(tr(key::WSJTX_COL_STATUS, lang));
                    ui.label("");
                    ui.end_row();
                    for row in rows {
                        let color = mark_color(row.mark, &palette);
                        let d = &row.decode;
                        ui.monospace(d.time_hhmmss());
                        ui.monospace(format!("{:+}", d.snr));
                        ui.monospace(format!("{:.1}", d.delta_time));
                        ui.monospace(d.delta_freq.to_string());
                        ui.label(egui::RichText::new(&d.message).monospace().color(color));
                        ui.colored_label(color, mark_label(row.mark, lang));
                        if d.cq_caller().is_some() {
                            // Identyfikator z dekodu: wciśnięcie na jednym wierszu i puszczenie
                            // na innym nie jest kliknięciem.
                            let button = ui.push_id(row.number, |ui| {
                                let name = tr(key::WSJTX_REPLY, lang);
                                let button = ui
                                    .small_button(name)
                                    .on_hover_text(tr(key::WSJTX_REPLY_HINT, lang));
                                a11y::named_with(button, || format!("{name}, {}", d.message))
                            });
                            if a11y::clicked_once(&button.inner) {
                                actions.push(WsjtxWindowAction::Reply(row.number));
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        });
    state.area = Some(crate::gui::callers_panel::rows_area(&drawn));
}

/// Rysuje stan połączenia, ustawienia i widok „Dekody”; zwraca wybrane akcje. Widok „Stacje”
/// rysuje [`crate::gui::callers_panel`].
pub fn render_wsjtx_contents(
    ui: &mut egui::Ui,
    state: &mut WsjtxLinkState,
    settings: &WsjtxSettings,
    lang: Lang,
) -> Vec<WsjtxWindowAction> {
    let mut actions = Vec::new();
    render_link_status(ui, state, settings.port, lang, &mut actions);
    ui.horizontal(|ui| {
        let queued = Msg::new(key::WSJTX_VIEW_QUEUE).arg("n", state.queue.list.items().len());
        for (view, name) in [
            (WsjtxView::Stations, tr(key::WSJTX_VIEW_STATIONS, lang)),
            (WsjtxView::Queue, &queued.text(lang)),
            (WsjtxView::Decodes, tr(key::WSJTX_VIEW_DECODES, lang)),
        ] {
            ui.selectable_value(&mut state.callers.view, view, name);
        }
        ui.separator();
        if state.callers.view == WsjtxView::Decodes {
            ui.checkbox(&mut state.only_cq, tr(key::WSJTX_ONLY_CQ, lang));
        }
        if state.callers.view != WsjtxView::Queue && ui.button(tr(key::BTN_CLEAR, lang)).clicked() {
            actions.push(WsjtxWindowAction::ClearDecodes);
        }
    });
    egui::CollapsingHeader::new(tr(key::WSJTX_SETTINGS, lang))
        .id_salt("wsjtx_settings")
        .show(ui, |ui| {
            let draft = state.draft.get_or_insert_with(|| settings.clone());
            if render_settings(ui, draft, lang) {
                actions.push(WsjtxWindowAction::ApplySettings(draft.clone()));
            }
        });
    ui.separator();
    if state.callers.view == WsjtxView::Decodes {
        render_decodes(ui, state, lang, &mut actions);
    }
    actions
}

pub fn render_wsjtx_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let window = egui::Window::new(tr(key::WSJTX_WINDOW_TITLE, lang)).default_size([680.0, 440.0]);
    app.show_module_window(ctx, Tile::Wsjtx, window, render_wsjtx_body);
}

/// Treść okna dekodów WSJT-X: okno albo kafelek pulpitu.
pub fn render_wsjtx_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut actions = Vec::new();
    render_strangers(ui, &app.digital.foreign, lang, &mut actions);
    let state = &mut app.digital.wsjtx;
    actions.extend(render_wsjtx_contents(ui, state, &app.config.wsjtx, lang));
    for action in actions {
        match action {
            WsjtxWindowAction::Reply(number) => app.reply_to_wsjtx_decode(number),
            WsjtxWindowAction::Halt { id, finish } => app.halt_wsjtx(Some(&id), finish),
            WsjtxWindowAction::Source { address, accept } => {
                app.answer_foreign_source(address, accept);
            }
            WsjtxWindowAction::ClearDecodes => {
                app.digital.wsjtx.decodes.clear();
                app.digital.wsjtx.held = None;
                app.digital.wsjtx.callers.list.retain(|_| false);
            }
            WsjtxWindowAction::ApplySettings(settings) => {
                app.digital.wsjtx.draft = None;
                app.apply_wsjtx_settings(settings);
            }
        }
    }
    match app.digital.wsjtx.callers.view {
        WsjtxView::Stations => crate::gui::callers_panel::render(app, ui),
        WsjtxView::Queue => crate::gui::queue_panel::render(app, ui),
        WsjtxView::Decodes => {}
    }
}
