// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::gui::bandmap_spots::JumpDirection;
use crate::gui::removal::{ClubsNext, Removal};
use crate::gui::shortcuts::{ActiveFocusContext, AppAction};
use eframe::egui;

impl SpLogApp {
    /// Czy otwarte jest jakiekolwiek okno modalne, dialog albo edytor (H-13, F-17).
    ///
    /// Jedno źródło prawdy dla bramki modalnej (PTT, makra zawodów, zmiana strony pulpitu)
    /// i dla `Esc`. Panele używane w trakcie łączności — terminal CW, Voice Keyer, moduły
    /// pulpitu, asystent operatora, monitor WSPR — nie są modalne. Okna robocze ma
    /// [`crate::gui::work_windows`]. Listy wszystkich okien pilnuje test.
    #[must_use]
    pub fn any_modal_open(&self) -> bool {
        let chrome = &self.gui.chrome;
        let dialogs = &self.gui.dialogs;
        let windows = &self.gui.windows;
        let chrome_open = chrome.show_command_palette
            || chrome.show_shortcuts_window
            || chrome.show_user_manual
            || chrome.show_welcome_wizard
            || chrome.show_about_window
            || chrome.show_legend_window;
        let dialog_open = dialogs.advanced_filter_dialog.is_open
            || dialogs.send_spot_dialog.is_open
            || dialogs.csv_export_dialog.is_open
            || dialogs.journal_dialog.is_open
            || dialogs.qsl_designer_dialog.is_open
            || dialogs.wol_dialog.is_open
            || dialogs.clubs_editor.is_open
            || dialogs.bandplan_editor.is_open
            || dialogs.astronomy_dialog.is_open
            || dialogs.sota_dialog.is_open
            || dialogs.iota_dialog.is_open
            || dialogs.states_dialog.is_open
            || dialogs.qsl_manager_dialog.is_open
            || dialogs.photo_viewer_dialog.is_open
            || dialogs.prefix_manager_dialog.is_open
            || dialogs.log_check.is_open
            || dialogs.open_calls.is_open()
            || dialogs.cw_terminal_dialog.standalone_confirm_open;
        let editor_open = self.log_view.editing_qso.is_some()
            || self.log_view.history.conflict.is_some()
            || self.log_view.history.large.is_some()
            || self.log_view.history.window.is_open
            || self.log_view.confirm_bulk_delete
            || self.log_view.grid.bulk.is_some()
            || self.gui.shortcuts.editor.is_some()
            || self.gui.profiles.question.is_some()
            || dialogs.live_question.is_some()
            || dialogs.removal.is_some()
            || self.digital.fldigi.fetch.is_some()
            || self.online.first_upload.is_some()
            || windows.show_cat_settings_window
            || windows.show_workspace_profiles_window
            || windows.show_multi_op_window
            || windows.show_quick_access_customizer
            || windows.show_status_bar_settings
            || windows.theme_accent_draft.is_some()
            || windows.show_column_settings
            || windows.show_station_profiles_window
            || windows.show_entry_commands
            || windows.show_entry_fields
            || self.gui.workspace.page_rename.is_some()
            || self.contest.show_custom_editor
            || self.cluster.show_add_cluster_dialog
            || self.duplicates.show_window
            || self.marketplace.show_window
            || self.plugins_ui.show_manager
            || self.online.show_online_sync_window
            || self.updates.show_update_window
            || self.updates.show_changelog_window;
        chrome_open || dialog_open || editor_open || self.storage_decision_pending()
    }

    /// Czy klawiatura należy do okna: otwartego z [`Self::any_modal_open`], pola wyszukiwania
    /// palety poleceń albo okna roboczego w użyciu.
    #[must_use]
    pub fn is_modal_context_open(&self, ctx: &egui::Context) -> bool {
        self.is_blocked_by_window(ctx)
            || (ctx.viewport_id() == egui::ViewportId::ROOT && self.work_window_in_use().is_some())
    }

    /// Czy otwarte okno blokuje też przyciski nadawania.
    fn is_blocked_by_window(&self, ctx: &egui::Context) -> bool {
        self.any_modal_open() || ctx.memory(|m| m.has_focus(egui::Id::new("modal_dialog_focus")))
    }

    /// `Esc` w kontekście modalnym: zamyka jedno okno, tak jak jego przycisk zamknięcia.
    /// Kreator startowy i modal nieudanego otwarcia bazy wymagają jawnej decyzji, więc `Esc`
    /// ich nie zamyka.
    pub fn close_top_modal(&mut self) {
        if let Some(window) = self.work_window_in_use() {
            window.close(self);
            return;
        }
        // Pytanie o konflikt leży nad innymi oknami; `Esc` porzuca zmianę jak „Anuluj”.
        if self.log_view.history.conflict.is_some() {
            self.answer_conflict(None);
            return;
        }
        if self.postpone_open_call() {
            return;
        }
        if self.log_view.history.large.take().is_some() {
            return;
        }
        if self.log_view.grid.bulk.take().is_some() {
            return;
        }
        if self.gui.profiles.question.take().is_some() {
            return;
        }
        if self.gui.dialogs.live_question.take().is_some() {
            return;
        }
        // Pytanie leży nad oknem, z którego wyszło; `Esc` znaczy „zostaw”.
        if self.gui.dialogs.removal.take().is_some() {
            return;
        }
        // Niezapisane zmiany w klubach nie znikają razem z oknem.
        let clubs = &self.gui.dialogs.clubs_editor;
        if clubs.is_open && clubs.has_changes() {
            self.ask_removal(Removal::ClubEdits(ClubsNext::Close), "");
            return;
        }
        if self.digital.fldigi.fetch.take().is_some() || self.online.first_upload.take().is_some() {
            return;
        }
        let journals = &mut self.gui.dialogs.journal_dialog;
        if journals.is_open && journals.step_back() {
            return;
        }
        let check = &mut self.gui.dialogs.log_check;
        if check.is_open {
            if !check.step_back() {
                check.is_open = false;
            }
            return;
        }
        // `Esc` najpierw zamyka pytanie okna skrótów, potem okno.
        if let Some(editor) = &mut self.gui.shortcuts.editor {
            if editor.pending.take().is_none() && editor.preview.take().is_none() {
                self.gui.shortcuts.editor = None;
            }
            return;
        }
        let chrome = &mut self.gui.chrome;
        let dialogs = &mut self.gui.dialogs;
        let windows = &mut self.gui.windows;
        let flags: [&mut bool; 41] = [
            &mut chrome.show_command_palette,
            &mut dialogs.advanced_filter_dialog.is_open,
            &mut dialogs.send_spot_dialog.is_open,
            &mut chrome.show_shortcuts_window,
            &mut chrome.show_user_manual,
            &mut chrome.show_about_window,
            &mut chrome.show_legend_window,
            &mut dialogs.csv_export_dialog.is_open,
            &mut dialogs.journal_dialog.is_open,
            &mut dialogs.qsl_designer_dialog.is_open,
            &mut dialogs.wol_dialog.is_open,
            &mut dialogs.clubs_editor.is_open,
            &mut dialogs.bandplan_editor.is_open,
            &mut dialogs.astronomy_dialog.is_open,
            &mut dialogs.sota_dialog.is_open,
            &mut dialogs.iota_dialog.is_open,
            &mut dialogs.states_dialog.is_open,
            &mut dialogs.qsl_manager_dialog.is_open,
            &mut dialogs.photo_viewer_dialog.is_open,
            &mut dialogs.prefix_manager_dialog.is_open,
            &mut dialogs.cw_terminal_dialog.standalone_confirm_open,
            &mut self.log_view.confirm_bulk_delete,
            &mut self.duplicates.confirm_delete,
            &mut self.log_view.history.window.is_open,
            &mut windows.show_cat_settings_window,
            &mut windows.show_workspace_profiles_window,
            &mut windows.show_multi_op_window,
            &mut windows.show_quick_access_customizer,
            &mut windows.show_status_bar_settings,
            &mut windows.show_column_settings,
            &mut windows.show_station_profiles_window,
            &mut windows.show_entry_commands,
            &mut windows.show_entry_fields,
            &mut self.contest.show_custom_editor,
            &mut self.cluster.show_add_cluster_dialog,
            &mut self.duplicates.show_window,
            &mut self.marketplace.show_window,
            &mut self.plugins_ui.show_manager,
            &mut self.online.show_online_sync_window,
            &mut self.updates.show_update_window,
            &mut self.updates.show_changelog_window,
        ];
        if let Some(flag) = flags.into_iter().find(|flag| **flag) {
            *flag = false;
        } else if self.log_view.editing_qso.is_some() {
            self.log_view.close_editor();
        } else if self.gui.windows.theme_accent_draft.is_some() {
            self.gui.windows.theme_accent_draft = None;
        } else if self.gui.workspace.page_rename.is_some() {
            self.gui.workspace.page_rename = None;
        }
    }

    /// Czy `Esc` w głównym formularzu QSO może wyczyścić formularz: nie przy otwartym
    /// oknie modalnym/palecie, nie przy otwartym oknie Contest i nie przy jawnym
    /// nadpisaniu kontekstu innym niż formularz QSO. W Mini HUD kafelek Contest nie jest
    /// rysowany, więc jego flaga `visible` nie blokuje tam `Esc` (re-audyt LOW-R2-03).
    #[must_use]
    pub fn main_qso_escape_allowed(&self, ctx: &egui::Context) -> bool {
        !self.is_modal_context_open(ctx)
            && (self.config.compact_hud_mode
                || !self.views.panel(crate::gui::state::Tile::Contest).visible)
            && self
                .active_focus_context_override
                .is_none_or(|c| c == ActiveFocusContext::MainQsoEntry)
    }

    /// Deterministycznie wyznacza aktywny kontekst fokusu użytkownika (GUI-001).
    ///
    /// Hierarchia priorytetów:
    /// ModalDialog → ContestQsoEntry → MainQsoEntry → LogFilter → SettingsTextEdit → OperatorAssistantTextEdit → LogTable → Global
    #[must_use]
    pub fn determine_active_focus_context(&self, ctx: &egui::Context) -> ActiveFocusContext {
        const MAIN_QSO_ENTRY_IDS: &[&str] = &[
            "qso_entry_callsign",
            "qso_entry_rst_sent",
            "qso_entry_rst_rcvd",
            "qso_entry_name",
            "qso_entry_grid",
            "qso_entry_qth",
            "qso_entry_pga",
            "qso_entry_iota",
            "qso_entry_state",
            "qso_entry_qsl_via",
            "qso_entry_comment",
        ];

        if let Some(explicit) = self.active_focus_context_override {
            return explicit;
        }

        // 1. Priorytet: ModalDialog
        if self.is_modal_context_open(ctx) {
            return ActiveFocusContext::ModalDialog;
        }

        // 2. Priorytet: ContestQsoEntry
        let contest_call_id = egui::Id::new("contest_entry_callsign");
        let contest_exch_id = egui::Id::new("contest_entry_exchange");
        let is_contest_focused =
            ctx.memory(|m| m.has_focus(contest_call_id) || m.has_focus(contest_exch_id));
        if is_contest_focused
            || (self.views.panel(crate::gui::state::Tile::Contest).visible
                && ctx.memory(|m| m.has_focus(egui::Id::new("splogbook_contest_window"))))
        {
            return ActiveFocusContext::ContestQsoEntry;
        }

        // 3. Priorytet: MainQsoEntry
        let is_main_qso_focused = ctx.memory(|m| {
            let ids = MAIN_QSO_ENTRY_IDS
                .iter()
                .chain(&crate::gui::manual_time_view::FIELD_IDS)
                .chain(&crate::gui::programme_fields::FIELD_IDS)
                .map(|id| egui::Id::new(*id));
            let sides = crate::gui::reference_fields::ROWS;
            let sides = sides.map(|(_, theirs, mine)| [theirs, mine]);
            let sides = sides
                .as_flattened()
                .iter()
                .map(|field| field.id("qso_entry"));
            ids.chain(sides).any(|id| m.has_focus(id))
        }) || self.entry.focus_callsign_requested;
        if is_main_qso_focused {
            return ActiveFocusContext::MainQsoEntry;
        }

        // 4. Priorytet: LogFilter
        let filter_id = egui::Id::new("log_filter_input");
        if ctx.memory(|m| m.has_focus(filter_id) || m.has_focus(egui::Id::new("filter_text_edit")))
        {
            return ActiveFocusContext::LogFilter;
        }

        // 5. Priorytet: SettingsTextEdit (adres klastra, znak w module Stacja). Okno profili
        // stacji jest edytorem, więc jego pola są już w kontekście `ModalDialog`.
        let settings_id = egui::Id::new("settings_text_edit");
        if ctx.memory(|m| {
            m.has_focus(settings_id) || m.has_focus(egui::Id::new("station_settings_input"))
        }) {
            return ActiveFocusContext::SettingsTextEdit;
        }

        // 6. Priorytet: OperatorAssistantTextEdit (pole nadawania terminala CW). Okno asystenta
        // operatora nie ma pola tekstowego, więc nie ma też własnego identyfikatora.
        let cw_id = egui::Id::new("cw_text_input");
        if ctx.memory(|m| m.has_focus(cw_id)) {
            return ActiveFocusContext::OperatorAssistantTextEdit;
        }

        // 7. Priorytet: LogTable
        let log_table_id = egui::Id::new("logbook_table");
        let log_cell_id = egui::Id::new(crate::gui::log_grid::CELL_ID);
        if ctx.memory(|m| m.has_focus(log_table_id) || m.has_focus(log_cell_id)) {
            return ActiveFocusContext::LogTable;
        }

        // 8. Priorytet: Global
        ActiveFocusContext::Global
    }

    /// Wylicza bramki wejściowe skrótów klawiaturowych na podstawie wiarygodnego API
    /// przypiętej wersji egui 0.36.2 oraz deterministycznego detektora IME (F-17).
    ///
    /// Wszystkie bramki są **fail-closed**: brak możliwości jednoznacznego odczytu stanu
    /// (np. brak jakiegokolwiek zdarzenia przy nieustawionym fokusie) zamyka bramkę.
    ///
    /// * fokus tekstowy — `Context::egui_wants_keyboard_input()` (dowolny widget ma fokus)
    ///   **oraz** `Context::text_edit_focused()` (fokusowany widget jest polem tekstowym),
    /// * fokus okna — `InputState::focused` oraz brak `Event::WindowFocused(false)` w klatce,
    /// * IME — [`crate::gui::ptt_input::PttImeTracker`] (egui 0.36.2 nie przechowuje stanu kompozycji),
    /// * modal — otwarte okno, które blokuje nadawanie; dla samej klawiatury także okno robocze
    ///   w użyciu ([`Self::is_modal_context_open`]).
    pub fn refresh_shortcut_gates(
        &mut self,
        ctx: &egui::Context,
    ) -> crate::gui::shortcuts::ShortcutGates {
        let window_focused = ctx.input(|input| {
            input.focused
                && !input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::WindowFocused(false)))
        });
        self.ptt.gates.window_focused = window_focused;
        self.ptt.gates.ime_composing = ctx.input(|input| self.ptt.ime.observe_frame(&input.events));
        self.refresh_focus_gates(ctx);
        let mut gates = self.ptt.gates;
        gates.modal_open |=
            self.determine_active_focus_context(ctx) == ActiveFocusContext::ModalDialog;

        // Utrata fokusu okna zeruje stan kompozycji IME — system przestaje ją dostarczać.
        if !window_focused {
            self.ptt.ime.reset();
        }

        gates
    }

    /// Bramki zależne od fokusu widgetów i otwartych okien: edycja tekstu i modal. Fokus okna i
    /// IME zostają z początku klatki, więc bez [`Self::refresh_shortcut_gates`] pozostają zamknięte.
    pub(crate) fn refresh_focus_gates(&mut self, ctx: &egui::Context) {
        self.ptt.gates.text_editing = ctx.egui_wants_keyboard_input() || ctx.text_edit_focused();
        self.ptt.gates.modal_open = match self.active_focus_context_override {
            Some(explicit) => explicit == ActiveFocusContext::ModalDialog,
            None => self.is_blocked_by_window(ctx),
        };
    }

    /// `Esc` zamyka niemodalne okno raportów awarii, gdy jest ono oknem na wierzchu i nie jest
    /// otwarte żadne okno modalne (`10B.1h`, `F-MED-14`). Klawisz jest wtedy zużyty, więc nie
    /// czyści przy okazji formularza QSO.
    fn close_crash_window_on_escape(&mut self, ctx: &egui::Context) {
        if !self.gui.chrome.crash_reports.show_window || self.is_modal_context_open(ctx) {
            return;
        }
        let window = egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::new(crate::gui::app::app_crash::CRASH_WINDOW_ID),
        );
        let on_top = ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)) == Some(window);
        if on_top && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.gui.chrome.crash_reports.show_window = false;
        }
    }

    /// Czy program czeka na decyzję po błędzie otwarcia bazy albo cofnięciu schematu, na koniec
    /// przywracania kopii albo na odpowiedź o QSO, które są tylko w pamięci.
    pub(super) fn storage_decision_pending(&self) -> bool {
        matches!(
            self.runtime.backup.storage,
            crate::gui::state::runtime::LogStorage::ReopenFailed { .. }
                | crate::gui::state::runtime::LogStorage::SchemaRolledBack { .. }
        ) || self.is_restoring()
            || self.asks_about_temporary_log()
    }

    /// Faza obsługi skrótów klawiaturowych, palety poleceń i wejść globalnych (GUI-001, F-17).
    pub fn handle_input_and_shortcuts(&mut self, ctx: &egui::Context) {
        self.follow_window_in_use(ctx);
        let gates = self.refresh_shortcut_gates(ctx);
        let active_context = self.determine_active_focus_context(ctx);
        let shortcut_context = active_context.to_shortcut_context();

        // F-17: kontrolowane zwolnienie nadawania po utracie fokusu okna (dokładnie jedna próba).
        self.release_ptt_on_focus_loss();
        if self.capture_shortcut(ctx) {
            return;
        }
        self.close_crash_window_on_escape(ctx);

        let registry = self.gui.shortcuts.registry.clone();
        // Zwolnienie nadawania działa także przy otwartym oknie, które blokuje inne skróty.
        if gates.modal_open && registry.take_ptt_off(ctx, &gates) {
            self.run_action(ctx, AppAction::PttOff);
            return;
        }
        if let Some(action) = registry.resolve(ctx, shortcut_context, &gates) {
            self.run_action(ctx, action);
        }
    }

    /// Wykonuje akcję skrótu, w głównym oknie albo w osobnym oknie Mini HUD.
    pub(crate) fn run_action(&mut self, ctx: &egui::Context, action: AppAction) {
        match action {
            AppAction::Undo => self.perform_undo(),
            AppAction::Redo => self.perform_redo(),
            AppAction::OpenStats => self.open_tile(crate::gui::state::Tile::Statistics),
            AppAction::ToggleShortcutsHelp => {
                self.gui.chrome.show_shortcuts_window = !self.gui.chrome.show_shortcuts_window;
            }
            AppAction::SaveQso => self.save_qso(),
            AppAction::EntrySplit => self.entry_split(ctx),
            AppAction::ToggleManualTime => self.toggle_manual_time(),
            AppAction::BestSuggestion => self.insert_best_suggestion(),
            AppAction::WipeQso | AppAction::NewQso => self.wipe_qso_form(),
            AppAction::LookupQrz => {
                let clean = self.entry.callsign.trim().to_uppercase();
                if clean.len() >= 3 {
                    self.lookup_active_callsign_online();
                }
            }
            AppAction::RefreshLog => self.reload_qsos(),
            AppAction::SendSpot => self.open_send_spot(),
            AppAction::PttOn => {
                let _ = self.dispatch_ptt(
                    crate::gui::ptt_input::PttActionSource::KeyboardShortcut,
                    crate::gui::ptt_input::PttIntent::RequestOn,
                );
            }
            AppAction::PttOff => {
                let _ = self.dispatch_ptt(
                    crate::gui::ptt_input::PttActionSource::KeyboardShortcut,
                    crate::gui::ptt_input::PttIntent::RequestOff,
                );
            }
            AppAction::ToggleVoiceKeyer => {
                self.voice_keyer.show_window = !self.voice_keyer.show_window;
            }
            AppAction::ToggleFullscreen => {
                self.gui.appearance.is_fullscreen = !self.gui.appearance.is_fullscreen;
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Fullscreen(self.gui.appearance.is_fullscreen),
                );
            }
            AppAction::OpenManual => {
                self.gui.chrome.show_user_manual = !self.gui.chrome.show_user_manual;
                self.gui.chrome.manual_section = None;
            }
            AppAction::OpenCommandPalette => {
                if self.gui.chrome.show_command_palette {
                    self.gui.chrome.show_command_palette = false;
                } else if !self.storage_decision_pending() {
                    // Paleta uruchamia dowolne polecenia, więc nie może ominąć okna, które
                    // blokuje program po błędzie bazy (`10B.1g`, `F-HIGH-09`).
                    self.gui.chrome.open_command_palette();
                }
            }
            AppAction::SaveConfig => self.save_station_config_explicitly(),
            AppAction::QuitApp => {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
            AppAction::FocusFilter => {
                self.gui.dialogs.advanced_filter_dialog.is_open = true;
            }
            // M-07: Ctrl+D/B/M przełączają panel w obie strony.
            AppAction::ToggleCluster => {
                self.toggle_tile(crate::gui::state::Tile::Cluster);
                if self.views.panel_cluster.visible {
                    self.gui.windows.show_cluster_panel = true;
                }
            }
            AppAction::ToggleBandmap => {
                self.toggle_tile(crate::gui::state::Tile::Bandmap);
                if self.views.panel_bandmap.visible {
                    self.gui.windows.show_bandmap_window = true;
                }
            }
            AppAction::ToggleWorldMap => {
                self.toggle_tile(crate::gui::state::Tile::WorldMap);
                if self.views.panel_world_map.visible {
                    self.world_map.show_window = true;
                }
            }
            // M-07: Ctrl+K otwiera i zamyka terminal CW (nie moduł makr CW).
            AppAction::ToggleCwTerminal => {
                let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
                terminal.is_open = !terminal.is_open;
            }
            AppAction::OpenProfiles => {
                self.gui.windows.show_station_profiles_window =
                    !self.gui.windows.show_station_profiles_window;
            }
            AppAction::ExportCsv => self.gui.dialogs.csv_export_dialog.open(),
            AppAction::ImportAdif => self.trigger_import_adif(),
            AppAction::CycleTheme => self.cycle_theme(),
            AppAction::FocusLog => self.focus_log_table(),
            AppAction::EditCell => self.edit_active_cell(),
            AppAction::EditLastQso => self.edit_last_qso(),
            AppAction::ContestSaveQso => self.contest.save_requested = true,
            AppAction::ContestMacro(index) => self.contest_macro(usize::from(index)),
            AppAction::ToggleContestMode => self.toggle_contest_mode(),
            AppAction::PreviousWorkspacePage => self.step_workspace_page(-1),
            AppAction::NextWorkspacePage => self.step_workspace_page(1),
            AppAction::PreviousNeededSpot => self.jump_to_needed_spot(JumpDirection::Previous),
            AppAction::NextNeededSpot => self.jump_to_needed_spot(JumpDirection::Next),
            AppAction::ToggleTxState => self.toggle_tx_state(),
            AppAction::HaltDigitalTx => self.halt_selected_wsjtx(false),
            AppAction::FinishDigitalTx => self.halt_selected_wsjtx(true),
            AppAction::CallQueued => self.call_from_queue(false),
            AppAction::CallNextQueued => self.call_from_queue(true),
            AppAction::FetchFromFldigi => self.fetch_from_fldigi(),
            AppAction::ContestWipeQso => {
                self.entry.callsign.clear();
                self.entry.rst_rcvd.clear();
                self.entry.exchange.clear();
                // `F-MED-13`: bez znaku nie ma podpowiedzi, kraju ani danych stacji.
                self.on_callsign_changed();
            }
            AppAction::EscapeCloseContext => self.close_top_modal(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::shortcuts::is_ctrl_modifier;

    #[test]
    fn test_is_ctrl_modifier() {
        let empty = egui::Modifiers::NONE;
        assert!(!is_ctrl_modifier(&empty));

        let ctrl_only = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        assert!(is_ctrl_modifier(&ctrl_only));

        let mac_cmd = egui::Modifiers {
            command: true,
            ..Default::default()
        };
        assert!(is_ctrl_modifier(&mac_cmd));

        let alt_only = egui::Modifiers {
            alt: true,
            ..Default::default()
        };
        assert!(!is_ctrl_modifier(&alt_only));
    }
}
