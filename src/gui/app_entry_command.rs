// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Polecenia w polu znaku (`v1.6.0`, Bramka `#2`): jedno wykonanie dla formularza, Mini HUD
//! i okna zawodów. Odczyt i plan są w [`crate::core::entry_command`]; tu jest podgląd, wykonanie
//! i pilnowanie, że polecenie nigdy nie zostanie zapisane jako znak.
//!
//! Żadne polecenie nie nadaje: tylko strojenie, tryb zawodów, okno spotu, operator i pomoc.

use super::SpLogApp;
use crate::cat::backend::CatBackendKind;
use crate::cat::tune::{SplitRequest, TuneRequest};
use crate::core::call_suggestions::is_pattern;
use crate::core::contest_session::OperatingMode;
use crate::core::entry_command::{
    self, Entry, EntryCommand, EntryContext, ModeChange, Plan, Refusal, RigMode, SplitChange,
    Tuning,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::log_cells;
use crate::gui::a11y;
use crate::gui::state::ToastSeverity;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Pola, z których `Enter` wykonuje polecenie.
const CALLSIGN_FIELDS: [&str; 2] = ["qso_entry_callsign", "contest_entry_callsign"];

/// Klawisz zatwierdzający wpis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKey {
    Enter,
    /// `Ctrl+Enter`: częstotliwość oznacza nadawanie w splicie.
    Split,
}

/// Podgląd wpisu przed `Enter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EntryPreview {
    Action(String),
    Refusal(String),
}

impl EntryPreview {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Action(text) | Self::Refusal(text) => text,
        }
    }
}

/// Znak dziesiętny częstotliwości w danym języku.
fn decimal_separator(lang: Language) -> char {
    if lang == Language::En { '.' } else { ',' }
}

fn khz(hz: u64, lang: Language) -> String {
    format!(
        "{} kHz",
        entry_command::format_khz(hz, decimal_separator(lang))
    )
}

/// Nazwa pasma do pokazania: `20m` → `20 m`.
fn band_label(band: &str) -> String {
    let digits = band
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(band.len());
    let (number, unit) = band.split_at(digits);
    format!("{number} {unit}")
}

const fn session_mode_label(mode: OperatingMode) -> &'static str {
    match mode {
        OperatingMode::Run => "RUN",
        OperatingMode::SearchAndPounce => "S&P",
    }
}

/// Powód odmowy słownie.
fn refusal_text(refusal: &Refusal, lang: Language) -> String {
    match refusal {
        Refusal::BadNumber => tr(key::ENTRY_CMD_ERR_NUMBER, lang).to_string(),
        Refusal::MegahertzNotation { khz } => {
            Msg::new(key::ENTRY_CMD_ERR_MHZ).arg("khz", khz).text(lang)
        }
        Refusal::BadArgument => tr(key::ENTRY_CMD_ERR_ARGUMENT, lang).to_string(),
        Refusal::BadCallsign => tr(key::ENTRY_CMD_ERR_CALLSIGN, lang).to_string(),
        Refusal::OutOfBand(hz) => Msg::new(key::ENTRY_CMD_ERR_OUT_OF_BAND)
            .arg("freq", khz(*hz, lang))
            .text(lang),
        Refusal::NotOnBand(band) => Msg::new(key::ENTRY_CMD_ERR_NOT_ON_BAND)
            .arg("band", band_label(band))
            .text(lang),
        Refusal::SplitOutOfBand(hz) => Msg::new(key::ENTRY_CMD_ERR_SPLIT_BAND)
            .arg("freq", khz(*hz, lang))
            .text(lang),
        Refusal::UnknownFrequency => tr(key::ENTRY_CMD_ERR_UNKNOWN_FREQ, lang).to_string(),
        Refusal::SplitNeedsNumber => tr(key::ENTRY_CMD_ERR_SPLIT_NUMBER, lang).to_string(),
        Refusal::Transmitting => tr(key::ENTRY_CMD_ERR_TRANSMITTING, lang).to_string(),
        Refusal::NoSession => tr(key::ENTRY_CMD_ERR_NO_SESSION, lang).to_string(),
        Refusal::ManualTime => tr(key::MANUAL_TIME_REFUSED, lang).to_string(),
    }
}

/// Emisje z przycisków VFO, które radio nadaje w trybie danych.
fn is_radio_data_mode(mode: &str) -> bool {
    matches!(mode, "FT8" | "FT4")
}

impl SpLogApp {
    /// Stan dla poleceń w polu znaku. Zaległe QSO (`2C`) nie ma radia: polecenie ustawia tylko
    /// pola, a bieżąca częstotliwość to ta z pola MHz.
    fn entry_context(&self) -> EntryContext<'_> {
        let radio = self.radio_context();
        let Some(manual) = &self.entry.manual else {
            return radio;
        };
        let mhz = log_cells::frequency(&manual.freq).ok().flatten();
        EntryContext {
            band: &self.entry.band,
            mode: &self.entry.mode,
            known_hz: mhz.map(|mhz| (mhz * 1_000_000.0).round() as u64),
            radio: false,
            split_on: false,
            transmitting: false,
            ..radio
        }
    }

    fn radio_context(&self) -> EntryContext<'_> {
        let cat = &self.cat;
        EntryContext {
            band: self.entry.live_band(),
            mode: self.entry.live_mode(),
            known_hz: cat
                .vfo
                .frequency_known
                .then_some(cat.rig_state.frequency_hz),
            radio: cat.connected,
            split_on: cat.vfo_split,
            transmitting: self.is_transmitting(),
            has_session: self
                .contest
                .session
                .as_ref()
                .is_some_and(|s| s.belongs_to(&self.active_journal.id)),
            station_call: &self.config.station.callsign,
            operator: self.config.operator_on_duty.trim(),
            last_qso: self
                .entry
                .lookup
                .last_saved
                .as_ref()
                .map(|(call, hz)| (call.as_str(), *hz)),
        }
    }

    /// Plan polecenia z pola znaku; `None`, gdy w polu jest znak albo nic.
    fn entry_plan(&self, entry_key: EntryKey) -> Option<Result<Plan, Refusal>> {
        self.plan_for(&self.entry.callsign, entry_key)
    }

    fn plan_for(&self, text: &str, entry_key: EntryKey) -> Option<Result<Plan, Refusal>> {
        let plan = Self::plan_in(text, entry_key, &self.entry_context());
        // Split i spot dotyczą tego, co dzieje się teraz na paśmie.
        let live_only = matches!(
            Self::command_in(text, entry_key),
            Some(Ok(EntryCommand::Split(_)
                | EntryCommand::Spot(_)
                | EntryCommand::SpotMe))
        ) || matches!(&plan, Some(Ok(Plan::Tune(t))) if t.split != SplitChange::Keep);
        if self.entry.manual.is_some() && live_only {
            return Some(Err(Refusal::ManualTime));
        }
        plan
    }

    fn command_in(text: &str, entry_key: EntryKey) -> Option<Result<EntryCommand, Refusal>> {
        match entry_command::read(text) {
            Entry::Callsign => None,
            Entry::Refused(refusal) => Some(Err(refusal)),
            Entry::Command(command) => Some(Ok(match entry_key {
                EntryKey::Enter => command,
                EntryKey::Split => entry_command::as_split(command),
            })),
        }
    }

    fn plan_in(
        text: &str,
        entry_key: EntryKey,
        ctx: &EntryContext<'_>,
    ) -> Option<Result<Plan, Refusal>> {
        let command = Self::command_in(text, entry_key)?;
        Some(command.and_then(|command| entry_command::plan(&command, ctx)))
    }

    /// Co zrobi `Enter` z bieżącym wpisem w polu znaku.
    pub(crate) fn entry_command_preview(&self) -> Option<EntryPreview> {
        let lang = self.gui.appearance.language;
        Some(match self.entry_plan(EntryKey::Enter)? {
            Ok(plan) => EntryPreview::Action(
                Msg::new(key::ENTRY_CMD_PREVIEW)
                    .arg("action", self.plan_text(&plan))
                    .text(lang),
            ),
            Err(refusal) => EntryPreview::Refusal(refusal_text(&refusal, lang)),
        })
    }

    /// Skutek polecenia wybranego w palecie; `None`, gdy tekst nie jest poleceniem.
    pub(crate) fn command_preview(&self, text: &str) -> Option<EntryPreview> {
        Some(match self.plan_for(text, EntryKey::Enter)? {
            Ok(plan) => EntryPreview::Action(self.plan_text(&plan)),
            Err(refusal) => {
                EntryPreview::Refusal(refusal_text(&refusal, self.gui.appearance.language))
            }
        })
    }

    /// Wykonuje polecenie wybrane w palecie. Tekst w polu znaku zostaje.
    pub(crate) fn run_command_text(&mut self, text: &str) {
        if let Some(Ok(plan)) = self.plan_for(text, EntryKey::Enter) {
            let done = self.plan_text(&plan);
            self.execute_plan(plan);
            self.gui.chrome.status_message = Some(done);
        }
    }

    /// Przycisk emisji w panelu VFO (`V160-L8`). Radio nie zna nazwy `FT8`, więc emisję cyfrową
    /// ustawia polecenie pola znaku: formularz dostaje `FT8`, a radio swój tryb danych.
    pub(crate) fn press_vfo_mode(&mut self, mode: &str) {
        if !is_radio_data_mode(mode) {
            self.set_vfo_mode(mode);
            return;
        }
        let plan = Self::plan_in(mode, EntryKey::Enter, &self.radio_context());
        if let Some(Ok(Plan::Mode(change))) = plan {
            let done = self.plan_text(&Plan::Mode(change));
            self.set_radio_mode(change);
            self.gui.chrome.status_message = Some(done);
        }
    }

    /// Czy przycisk emisji pokazuje bieżącą emisję.
    pub(crate) fn is_vfo_mode(&self, mode: &str) -> bool {
        if is_radio_data_mode(mode) {
            self.entry.live_mode() == mode
        } else {
            self.cat.rig_state.mode == mode
        }
    }

    /// Nazwa emisji danych dla sterownika radia; `None`, gdy zależy ona od modelu i program
    /// jej nie zna.
    fn rig_mode(&self, mode: RigMode) -> Option<(String, u32)> {
        match mode {
            RigMode::Named(name, width) => Some((name.to_string(), width)),
            RigMode::DataUsb => {
                let name = match self.cat_backend_kind() {
                    CatBackendKind::Hamlib | CatBackendKind::Tci => "PKTUSB",
                    CatBackendKind::IcomCiV
                    | CatBackendKind::Kenwood
                    | CatBackendKind::Yaesu
                    | CatBackendKind::Elecraft
                    | CatBackendKind::FlexRadio => "DATA",
                    CatBackendKind::Flrig | CatBackendKind::So2r => return None,
                };
                Some((name.to_string(), 3000))
            }
        }
    }

    /// Dokładny skutek planu, wspólny dla podglądu i potwierdzenia.
    fn plan_text(&self, plan: &Plan) -> String {
        let lang = self.gui.appearance.language;
        let mode_parts = |change: &ModeChange| {
            let mut parts = vec![change.form.to_string()];
            let radio = self.cat.connected && self.entry.manual.is_none();
            if radio && self.rig_mode(change.rig).is_none() {
                parts.push(tr(key::ENTRY_CMD_RADIO_MODE_KEPT, lang).to_string());
            }
            parts
        };
        let split_text = |on: bool| {
            let text = if on {
                key::ENTRY_CMD_SPLIT_ON
            } else {
                key::ENTRY_CMD_SPLIT_OFF
            };
            tr(text, lang).to_string()
        };
        match plan {
            Plan::Tune(tuning) => {
                let mut parts = Vec::new();
                if let Some(hz) = tuning.frequency_hz {
                    parts.push(khz(hz, lang));
                }
                parts.push(band_label(tuning.band));
                match &tuning.mode {
                    Some(change) => parts.extend(mode_parts(change)),
                    None if !self.entry.mode.is_empty() => parts.push(self.entry.mode.clone()),
                    None => {}
                }
                match tuning.split {
                    SplitChange::Keep => {}
                    SplitChange::Off => parts.push(split_text(false)),
                    SplitChange::On => parts.push(split_text(true)),
                    SplitChange::At(hz) => parts.push(
                        Msg::new(key::ENTRY_CMD_TX)
                            .arg("freq", khz(hz, lang))
                            .text(lang),
                    ),
                }
                parts.join(" · ")
            }
            Plan::Mode(change) => mode_parts(change).join(" · "),
            Plan::Split(on) => split_text(*on),
            Plan::Session(mode) => Msg::new(key::ENTRY_CMD_SESSION)
                .arg("mode", session_mode_label(*mode))
                .text(lang),
            Plan::Spot { call, hz } => {
                let mut what = Vec::new();
                if !call.is_empty() {
                    what.push(call.clone());
                }
                if let Some(hz) = hz {
                    what.push(khz(*hz, lang));
                }
                Msg::new(key::ENTRY_CMD_SPOT)
                    .arg("what", what.join(" · "))
                    .text(lang)
            }
            Plan::Operator(Some(call)) | Plan::ShowOperator(call) => {
                Msg::new(key::ENTRY_CMD_OPERATOR)
                    .arg("call", call)
                    .text(lang)
            }
            Plan::Operator(None) => Msg::new(key::ENTRY_CMD_OPERATOR_STATION)
                .arg("call", &self.config.station.callsign)
                .text(lang),
            Plan::Help => tr(key::ENTRY_CMD_HELP_TITLE, lang).to_string(),
        }
    }

    /// `Enter` w formularzu, Mini HUD albo oknie zawodów. `true` znaczy, że wpis nie jest znakiem
    /// i klawisz jest obsłużony: nie wolno go przekazać do zapisu ani do ESM.
    ///
    /// Polecenie wykonuje tylko `Enter` z pola znaku; z innego pola jest odmowa zapisu.
    pub(crate) fn entry_enter(&mut self, from_callsign: bool) -> bool {
        if !from_callsign {
            return self.refuse_command_as_callsign();
        }
        self.run_entry_command(EntryKey::Enter)
    }

    /// `Ctrl+Enter`: działa tylko z fokusem w polu znaku.
    pub(crate) fn entry_split(&mut self, ctx: &egui::Context) {
        let focused = ctx.memory(|m| {
            CALLSIGN_FIELDS
                .iter()
                .any(|id| m.has_focus(egui::Id::new(id)))
        });
        if focused {
            self.run_entry_command(EntryKey::Split);
        }
    }

    /// Wykonuje polecenie z pola znaku. Udane czyści pole, nieudane zostawia tekst i podaje
    /// powód. `false`: w polu jest znak albo nic.
    fn run_entry_command(&mut self, entry_key: EntryKey) -> bool {
        let Some(plan) = self.entry_plan(entry_key) else {
            return false;
        };
        let lang = self.gui.appearance.language;
        match plan {
            Ok(plan) => {
                let done = self.plan_text(&plan);
                self.entry.callsign.clear();
                self.on_callsign_changed();
                self.execute_plan(plan);
                self.gui.chrome.status_message = Some(done.clone());
                self.entry.lookup.command_done = done;
            }
            Err(refusal) => {
                let reason = refusal_text(&refusal, lang);
                self.gui
                    .chrome
                    .push_status_toast(ToastSeverity::Warning, reason);
            }
        }
        true
    }

    /// Wpis będący poleceniem albo samą liczbą nie może zostać zapisany jako znak, bez względu
    /// na drogę zapisu. `true` = odmowa z komunikatem.
    pub(crate) fn refuse_command_as_callsign(&mut self) -> bool {
        let refusal = if is_pattern(&self.entry.callsign) {
            key::SUGGEST_NOT_A_CALL
        } else if entry_command::is_not_a_callsign(&self.entry.callsign) {
            key::ENTRY_CMD_NOT_A_CALL
        } else {
            return false;
        };
        let text = Msg::new(refusal)
            .arg("text", self.entry.callsign.trim())
            .text(self.gui.appearance.language);
        self.gui
            .chrome
            .push_status_toast(ToastSeverity::Error, text);
        true
    }

    fn execute_plan(&mut self, plan: Plan) {
        match plan {
            Plan::Tune(tuning) => self.execute_tuning(&tuning),
            Plan::Mode(change) => self.execute_mode(change),
            Plan::Split(on) => self.set_vfo_split(on),
            Plan::Session(mode) => self.set_contest_mode(mode),
            Plan::Spot { call, hz } => {
                let freq_khz = hz.unwrap_or(0) as f64 / 1000.0;
                self.gui.dialogs.send_spot_dialog.open_with(&call, freq_khz);
            }
            Plan::Operator(call) => {
                self.config.operator_on_duty = call.unwrap_or_default();
                self.save_station_config();
            }
            Plan::ShowOperator(_) => {}
            Plan::Help => self.gui.windows.show_entry_commands = true,
        }
    }

    fn execute_tuning(&mut self, tuning: &Tuning) {
        if self.entry.manual.is_some() {
            if let Some(change) = tuning.mode {
                self.entry.mode = change.form.to_string();
            }
            self.set_manual_tuning(tuning.band, tuning.frequency_hz);
            return;
        }
        self.entry.band = tuning.band.to_string();
        let mode = tuning.mode.and_then(|change| {
            self.entry.mode = change.form.to_string();
            self.rig_mode(change.rig)
        });
        let split = match tuning.split {
            SplitChange::Keep | SplitChange::On => SplitRequest::Keep,
            SplitChange::Off => SplitRequest::Off,
            SplitChange::At(hz) => SplitRequest::On(hz),
        };
        if let Some(frequency_hz) = tuning.frequency_hz {
            self.tune_radio(TuneRequest {
                frequency_hz,
                mode,
                split,
            });
        } else if split == SplitRequest::Off {
            self.cat.set_known_split(false);
        }
    }

    fn execute_mode(&mut self, change: ModeChange) {
        if self.entry.manual.is_some() {
            self.entry.mode = change.form.to_string();
        } else {
            self.set_radio_mode(change);
        }
    }

    /// Emisja radia razem z emisją pracy na żywo.
    fn set_radio_mode(&mut self, change: ModeChange) {
        if let Some((name, passband_hz)) = self.rig_mode(change.rig) {
            self.cat.rig_state.mode.clone_from(&name);
            self.cat.rig_state.passband_hz = passband_hz;
            self.cat.runtime.set_mode(name, passband_hz);
        }
        self.entry.follow_mode(change.form);
    }

    /// Strojenie jedną uporządkowaną sekwencją (częstotliwość, emisja, split) razem ze stanem
    /// lokalnym do czasu odczytu z radia. Wspólne dla spotu i poleceń w polu znaku.
    pub(crate) fn tune_radio(&mut self, request: TuneRequest) {
        self.cat.set_known_frequency(request.frequency_hz);
        if let Some((mode, passband_hz)) = &request.mode {
            self.cat.rig_state.mode.clone_from(mode);
            self.cat.rig_state.passband_hz = *passband_hz;
        }
        match request.split {
            SplitRequest::On(tx_hz) => {
                self.cat.set_known_split(true);
                self.cat.rig_state.tx_frequency_hz = Some(tx_hz);
            }
            SplitRequest::Off => self.cat.set_known_split(false),
            SplitRequest::Keep => {}
        }
        self.cat.runtime.tune(request);
    }

    /// Operator przy stacji, gdy jest inny niż operator stacji (`OPON`).
    pub(crate) fn operator_on_duty(&self) -> Option<&str> {
        let call = self.config.operator_on_duty.trim();
        (!call.is_empty()).then_some(call)
    }

    /// Wpisuje operatora przy stacji do nowego QSO, jeśli QSO nie ma własnego.
    pub(crate) fn stamp_operator(&self, qso: &mut crate::core::qso::QsoRecord) {
        if qso
            .operator
            .as_deref()
            .is_none_or(|op| op.trim().is_empty())
            && let Some(call) = self.operator_on_duty()
        {
            qso.operator = Some(call.to_string());
        }
    }

    /// Podgląd polecenia pod polem znaku. Leży nad układem, więc nie przesuwa pól wpisu.
    /// Region `Polite` jest rysowany w każdej klatce, a jego treść zmienia się tylko z wpisem.
    pub(crate) fn render_entry_preview(&mut self, ui: &egui::Ui, field: &egui::Response) {
        let active = field.has_focus() && !self.is_modal_context_open(ui.ctx());
        let preview = if active {
            self.entry_command_preview()
        } else {
            None
        };
        let announced = match &preview {
            Some(preview) => preview.text(),
            // Potwierdzenie wykonania zostaje w regionie do następnego wpisu.
            None if field.has_focus() && self.entry.callsign.is_empty() => {
                &self.entry.lookup.command_done
            }
            None => "",
        };
        a11y::status_region(
            ui.ctx(),
            field.id.with("entry_command_status"),
            egui::accesskit::Live::Polite,
            announced,
        );
        let Some(preview) = preview else {
            return;
        };
        let palette = ui.palette();
        let (icon, color) = match &preview {
            EntryPreview::Action(_) => ("⏎", palette.accent),
            EntryPreview::Refusal(_) => ("⚠", palette.warning),
        };
        // Pasek operacyjny leży na dole okna: tam podgląd jest nad polem.
        let below = field.rect.bottom() + 40.0 < ui.ctx().content_rect().bottom();
        let (pivot, position) = if below {
            (egui::Align2::LEFT_TOP, field.rect.left_bottom())
        } else {
            (egui::Align2::LEFT_BOTTOM, field.rect.left_top())
        };
        egui::Area::new(field.id.with("entry_command_preview"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .pivot(pivot)
            .fixed_pos(position)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(360.0);
                    ui.label(
                        egui::RichText::new(format!("{icon} {}", preview.text()))
                            .strong()
                            .color(color),
                    );
                });
            });
    }

    /// Okno z listą poleceń (`HELP` albo menu Pomoc).
    pub(crate) fn render_entry_commands_window(&mut self, ctx: &egui::Context) {
        if !self.gui.windows.show_entry_commands {
            return;
        }
        let lang = self.gui.appearance.language;
        let mut is_open = true;
        let split_key = self
            .gui
            .shortcuts
            .registry
            .key_text(crate::gui::shortcuts::AppAction::EntrySplit, lang);
        egui::Window::new(format!("⌨ {}", tr(key::ENTRY_CMD_HELP_TITLE, lang)))
            .id(egui::Id::new("entry_commands_window"))
            .open(&mut is_open)
            .default_size([560.0, 420.0])
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.label(tr(key::ENTRY_CMD_HELP_INTRO, lang));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("entry_commands_grid")
                        .num_columns(2)
                        .spacing([20.0, 6.0])
                        .striped(true)
                        .show(ui, |ui| {
                            for (commands, description) in HELP_ROWS {
                                ui.monospace(
                                    egui::RichText::new(commands.replace("{key}", &split_key))
                                        .strong()
                                        .color(palette.warning),
                                );
                                ui.label(tr(description, lang));
                                ui.end_row();
                            }
                        });
                });
            });
        self.gui.windows.show_entry_commands = is_open;
    }
}

/// Lista poleceń w oknie pomocy.
const HELP_ROWS: [(&str, crate::core::i18n::Key); 13] = [
    ("14025   14025.1", key::ENTRY_CMD_HELP_FREQ),
    ("74   025.1", key::ENTRY_CMD_HELP_SHORT),
    ("0", key::ENTRY_CMD_HELP_EDGE),
    ("+2   -3", key::ENTRY_CMD_HELP_OFFSET),
    (
        "CW  SSB  USB  LSB  AM  FM\nRTTY  FT8  FT4  PSK31 …",
        key::ENTRY_CMD_HELP_MODE,
    ),
    ("20M   40M   70CM", key::ENTRY_CMD_HELP_BAND),
    ("UP 2   DOWN 1   UP", key::ENTRY_CMD_HELP_UP),
    (
        "SPLIT 14205   SPLIT +5\n14205 {key}",
        key::ENTRY_CMD_HELP_SPLIT,
    ),
    ("SPLIT   NOSPLIT", key::ENTRY_CMD_HELP_SPLIT_SWITCH),
    ("RUN   S&P   SP", key::ENTRY_CMD_HELP_SESSION),
    ("SPOT   SPOT SP6ABC   SPOTME", key::ENTRY_CMD_HELP_SPOT),
    ("OPON SP6ABC   OPON   OPOFF", key::ENTRY_CMD_HELP_OPERATOR),
    ("HELP", key::ENTRY_CMD_HELP_HELP),
];
