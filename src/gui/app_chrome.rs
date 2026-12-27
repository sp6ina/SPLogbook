// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::i18n::{key, tr};
use crate::gui::a11y;
use crate::gui::theme::{
    SPACE_SM, TEXT_BODY, TEXT_CAPTION, TEXT_SUBHEADING, ThemeExt, toast_accent,
};

/// Maksymalna szerokość tekstu pojedynczego toastu (dłuższe komunikaty zawijają się).
const TOAST_TEXT_MAX_WIDTH: f32 = 380.0;

/// Stałe regiony `live` toastów (AccessKit, D-07): uprzejmy (informacja, sukces) i pilny
/// (ostrzeżenie, błąd). Rysowane w każdej klatce, także puste.
pub(crate) const TOAST_STATUS_POLITE_ID: &str = "status_toast_live_polite";
pub(crate) const TOAST_STATUS_ASSERTIVE_ID: &str = "status_toast_live_assertive";

/// Szerokość okna, powyżej której pasek statusu pokazuje napis wersji.
const STATUS_BAR_VERSION_MIN_WIDTH: f32 = 1600.0;
/// Minimalna szerokość, od której komunikat statusu jest w ogóle pokazywany (skracany wielokropkiem).
const STATUS_MESSAGE_MIN_WIDTH: f32 = 80.0;
use crate::core::station::{StatusBarConfig, StatusItem};
use eframe::egui;

/// Nazwa elementu paska stanu w oknie personalizacji.
fn status_item_label(item: StatusItem, lang: crate::core::i18n::Language) -> &'static str {
    let k = match item {
        StatusItem::Message => key::STATUSBAR_ITEM_MESSAGE,
        StatusItem::Rst => key::STATUSBAR_ITEM_RST,
        StatusItem::Solar => key::STATUSBAR_ITEM_SOLAR,
        StatusItem::Journal => key::STATUSBAR_ITEM_JOURNAL,
        StatusItem::Profile => key::STATUSBAR_ITEM_PROFILE,
        StatusItem::Cat => key::STATUSBAR_ITEM_CAT,
        StatusItem::Cluster => key::STATUSBAR_ITEM_CLUSTER,
        StatusItem::Utc => key::STATUSBAR_ITEM_UTC,
        StatusItem::Version => key::STATUSBAR_ITEM_VERSION,
    };
    tr(k, lang)
}

/// Tytuł grupy w oknie pomocy skrótów.
pub(crate) fn shortcut_section_key(
    section: crate::gui::shortcuts::HelpSection,
) -> crate::core::i18n::Key {
    use crate::gui::shortcuts::HelpSection;
    match section {
        HelpSection::Logging => key::SHORTCUTS_SEC_LOGGING,
        HelpSection::Transceiver => key::SHORTCUTS_SEC_TRANSCEIVER,
        HelpSection::Contest => key::SHORTCUTS_SEC_CONTEST,
        HelpSection::Tools => key::SHORTCUTS_SEC_TOOLS,
    }
}

/// Opis akcji w oknie pomocy skrótów.
pub(crate) fn shortcut_description_key(
    action: crate::gui::shortcuts::AppAction,
) -> crate::core::i18n::Key {
    use crate::gui::shortcuts::AppAction;
    match action {
        AppAction::Undo => key::SHORTCUTS_UNDO,
        AppAction::Redo => key::SHORTCUTS_REDO,
        AppAction::OpenStats => key::SHORTCUTS_STATS,
        AppAction::ToggleShortcutsHelp => key::SHORTCUTS_SHORTCUTS_HELP,
        AppAction::SaveQso => key::SHORTCUTS_SAVE_QSO,
        AppAction::EntrySplit => key::SHORTCUTS_ENTRY_SPLIT,
        AppAction::ToggleManualTime => key::SHORTCUTS_MANUAL_TIME,
        AppAction::BestSuggestion => key::SHORTCUTS_BEST_SUGGESTION,
        AppAction::WipeQso => key::SHORTCUTS_WIPE_FORM,
        AppAction::LookupQrz => key::SHORTCUTS_CALLBOOK_LOOKUP,
        AppAction::RefreshLog => key::SHORTCUTS_REFRESH_LOG,
        AppAction::SendSpot => key::SHORTCUTS_SPOT_DX,
        AppAction::PttOn => key::SHORTCUTS_PTT_ON,
        AppAction::PttOff => key::SHORTCUTS_PTT_OFF,
        AppAction::ToggleVoiceKeyer => key::SHORTCUTS_VOICE_KEYER,
        AppAction::ToggleFullscreen => key::SHORTCUTS_FULLSCREEN,
        AppAction::OpenManual => key::SHORTCUTS_USER_MANUAL,
        AppAction::OpenCommandPalette => key::SHORTCUTS_COMMAND_PALETTE,
        AppAction::SaveConfig => key::SHORTCUTS_SAVE_CONFIG,
        AppAction::QuitApp => key::SHORTCUTS_QUIT,
        AppAction::FocusFilter => key::SHORTCUTS_SEARCH_FILTERS,
        AppAction::NewQso => key::SHORTCUTS_NEW_QSO,
        AppAction::ToggleCluster => key::SHORTCUTS_DX_CLUSTER,
        AppAction::ToggleBandmap => key::SHORTCUTS_BANDMAP,
        AppAction::ToggleWorldMap => key::SHORTCUTS_GREYLINE_MAP,
        AppAction::ToggleCwTerminal => key::SHORTCUTS_CW_TERMINAL,
        AppAction::OpenProfiles => key::SHORTCUTS_STATION_PROFILES,
        AppAction::ExportCsv => key::SHORTCUTS_EXPORT_CSV,
        AppAction::ImportAdif => key::SHORTCUTS_IMPORT_ADIF,
        AppAction::CycleTheme => key::SHORTCUTS_TOGGLE_THEME,
        AppAction::FocusLog => key::SHORTCUTS_FOCUS_TABLE,
        AppAction::EditCell => key::SHORTCUTS_EDIT_CELL,
        AppAction::EditLastQso => key::SHORTCUTS_EDIT_LAST_QSO,
        AppAction::EscapeCloseContext => key::SHORTCUTS_CLOSE_DIALOG,
        AppAction::ContestSaveQso => key::SHORTCUTS_CONTEST_SAVE,
        AppAction::ContestWipeQso => key::SHORTCUTS_CONTEST_WIPE,
        AppAction::ContestMacro(_) => key::SHORTCUTS_CONTEST_MACRO,
        AppAction::ToggleContestMode => key::SHORTCUTS_CONTEST_TOGGLE_MODE,
        AppAction::PreviousWorkspacePage => key::SHORTCUTS_PREVIOUS_PAGE,
        AppAction::NextWorkspacePage => key::SHORTCUTS_NEXT_PAGE,
        AppAction::PreviousNeededSpot => key::SHORTCUTS_PREVIOUS_NEEDED_SPOT,
        AppAction::NextNeededSpot => key::SHORTCUTS_NEXT_NEEDED_SPOT,
        AppAction::ToggleTxState => key::SHORTCUTS_TOGGLE_TX_STATE,
        AppAction::HaltDigitalTx => key::SHORTCUTS_HALT_DIGITAL_TX,
        AppAction::FinishDigitalTx => key::SHORTCUTS_FINISH_DIGITAL_TX,
        AppAction::CallQueued => key::SHORTCUTS_CALL_QUEUED,
        AppAction::CallNextQueued => key::SHORTCUTS_CALL_NEXT_QUEUED,
        AppAction::FetchFromFldigi => key::SHORTCUTS_FLDIGI_FETCH,
    }
}

impl SpLogApp {
    pub fn render_chrome_bars(&mut self, ui: &mut egui::Ui) {
        // Górny pasek menu systemowego oraz pasek szybkiego dostępu (bez kolizji!)
        egui::Panel::top("top_menu_bar").show(ui, |ui| {
            render_menu_bar(self, ui);
            ui.separator();
            render_main_toolbar(self, ui);
        });

        self.render_memory_only_banner(ui);
        self.render_config_recovery_banner(ui);
        self.render_crash_banner(ui);
        self.render_reference_banner(ui);

        // Dolny pasek statusu stacji
        self.render_status_bar(ui);
    }

    /// Trwały pasek trybu tylko-RAM: dziennik nie trafia na dysk (B-05). Nie da się go ukryć.
    fn render_memory_only_banner(&mut self, ui: &mut egui::Ui) {
        if self.runtime.backup.storage != crate::gui::state::runtime::LogStorage::MemoryOnly {
            return;
        }
        let lang = self.gui.appearance.language;
        egui::Panel::top("memory_only_log_banner").show(ui, |ui| {
            let palette = ui.palette();
            ui.label(
                egui::RichText::new(format!("⚠ {}", tr(key::DB_REOPEN_MEMORY_ONLY_BANNER, lang)))
                    .size(TEXT_BODY)
                    .strong()
                    .color(palette.danger),
            );
        });
    }

    /// Trwały pasek trybu awaryjnego konfiguracji z jawnym zapisem ustawień (H-07).
    fn render_config_recovery_banner(&mut self, ui: &mut egui::Ui) {
        if !self.paths.config_auto_save_disabled {
            return;
        }
        let lang = self.gui.appearance.language;
        let message = crate::core::i18n::Msg::new(key::CONFIG_RECOVERY_BANNER)
            .arg("path", self.paths.config_file_path.display())
            .text(lang);
        let mut save = false;
        egui::Panel::top("config_recovery_banner").show(ui, |ui| {
            let palette = ui.palette();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("⚠ {message}"))
                        .size(TEXT_BODY)
                        .color(palette.warning),
                );
                save = ui.button(tr(key::CONFIG_RECOVERY_SAVE, lang)).clicked();
            });
        });
        if save {
            self.save_station_config_explicitly();
        }
    }

    /// Pasek pod menu, gdy pliki krajów nie są wczytane. Znika sam po instalacji danych;
    /// można go ukryć do końca sesji.
    fn render_reference_banner(&mut self, ui: &mut egui::Ui) {
        if self.gui.chrome.reference_banner_dismissed {
            return;
        }
        let status = crate::core::reference::loader::last_status();
        let Some(message) = app_reference::country_files_banner(&status.country_files) else {
            return;
        };
        let lang = self.gui.appearance.language;
        egui::Panel::top("reference_data_banner").show(ui, |ui| {
            let palette = ui.palette();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("⚠ {}", tr(message, lang)))
                        .size(TEXT_BODY)
                        .color(palette.warning),
                );
                if ui.button(tr(key::REF_CF_BANNER_DOWNLOAD, lang)).clicked() {
                    self.trigger_country_files_download();
                }
                if ui.button(tr(key::REF_CF_BANNER_IMPORT, lang)).clicked() {
                    self.trigger_country_files_import();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if a11y::named(ui.small_button("✖"), tr(key::REF_CF_BANNER_HIDE, lang))
                        .on_hover_text(tr(key::REF_CF_BANNER_HIDE, lang))
                        .clicked()
                    {
                        self.gui.chrome.reference_banner_dismissed = true;
                    }
                });
            });
        });
    }

    /// Okno personalizacji paska stanu: widoczność elementów i kolejność lewej strony.
    pub fn render_status_bar_settings(&mut self, ctx: &egui::Context) {
        if !self.gui.windows.show_status_bar_settings {
            return;
        }
        let lang = self.gui.appearance.language;
        let mut open = true;
        let mut changed = false;
        egui::Window::new(tr(key::STATUSBAR_CUSTOMIZE_TITLE, lang))
            .id(egui::Id::new("status_bar_settings"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.label(
                    egui::RichText::new(tr(key::STATUSBAR_CUSTOMIZE_HINT, lang))
                        .size(TEXT_CAPTION)
                        .color(palette.text_muted),
                );
                ui.separator();
                ui.strong(tr(key::STATUSBAR_LEFT_SIDE, lang));
                let left = self.config.status_bar.left_ordered();
                let last = left.len().saturating_sub(1);
                let mut moved = None;
                egui::Grid::new("status_bar_left_grid")
                    .num_columns(3)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for (index, item) in left.iter().copied().enumerate() {
                            let mut visible = self.config.status_bar.is_visible(item);
                            if ui
                                .checkbox(&mut visible, status_item_label(item, lang))
                                .changed()
                            {
                                self.config.status_bar.set_visible(item, visible);
                                changed = true;
                            }
                            if crate::gui::a11y::named_with(
                                ui.add_enabled(index > 0, egui::Button::new("⏶").small()),
                                || {
                                    format!(
                                        "{}: {}",
                                        tr(key::TOOLBAR_MOVE_LEFT, lang),
                                        status_item_label(item, lang)
                                    )
                                },
                            )
                            .on_hover_text(tr(key::TOOLBAR_MOVE_LEFT, lang))
                            .clicked()
                            {
                                moved = Some((item, -1));
                            }
                            if crate::gui::a11y::named_with(
                                ui.add_enabled(index < last, egui::Button::new("⏷").small()),
                                || {
                                    format!(
                                        "{}: {}",
                                        tr(key::TOOLBAR_MOVE_RIGHT, lang),
                                        status_item_label(item, lang)
                                    )
                                },
                            )
                            .on_hover_text(tr(key::TOOLBAR_MOVE_RIGHT, lang))
                            .clicked()
                            {
                                moved = Some((item, 1));
                            }
                            ui.end_row();
                        }
                    });
                if let Some((item, step)) = moved {
                    self.config.status_bar.move_left_item(item, step);
                    changed = true;
                }
                ui.separator();
                ui.strong(tr(key::STATUSBAR_RIGHT_SIDE, lang));
                for item in StatusItem::RIGHT {
                    let mut visible = self.config.status_bar.is_visible(item);
                    if ui
                        .checkbox(&mut visible, status_item_label(item, lang))
                        .changed()
                    {
                        self.config.status_bar.set_visible(item, visible);
                        changed = true;
                    }
                }
                ui.separator();
                if ui.button(tr(key::TOOLBAR_RESTORE_DEFAULTS, lang)).clicked() {
                    self.config.status_bar = StatusBarConfig::default();
                    changed = true;
                }
            });
        if changed {
            self.save_station_config();
        }
        self.gui.windows.show_status_bar_settings = open;
    }

    /// Dolny pasek statusu. Lewa i prawa strona nigdy na siebie nie nachodzą:
    ///
    /// * **prawa (krytyczna, zawsze w całości):** TX/RX, CAT, Klaster, UTC (oraz napis
    ///   wersji tylko przy bardzo szerokim oknie),
    /// * **lewa:** częstotliwość/pasmo/tryb zawsze; elementy drugorzędne (komunikat
    ///   statusu, dziennik, SFI, RST, profil) dobierane wg priorytetu do pozostałej
    ///   szerokości — komunikat skraca się wielokropkiem, reszta chowa się w całości.
    ///
    /// Stan TX pochodzi wyłącznie z arbitra i z odczytów radia, tak jak w panelu VFO.
    pub fn render_status_bar(&mut self, ui: &mut egui::Ui) {
        let panel = egui::Panel::bottom("bottom_status_bar").show(ui, |ui| {
            let lang = self.gui.appearance.language;
            let palette = ui.palette();
            let bar = self.config.status_bar.clone();
            let show_version = bar.is_visible(StatusItem::Version)
                && ui.ctx().content_rect().width() > STATUS_BAR_VERSION_MIN_WIDTH;
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if show_version {
                        ui.label(
                            egui::RichText::new(format!(
                                "SPLogbook v{} | SP6INA | GPLv3",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .size(TEXT_CAPTION)
                            .color(palette.text_subtle),
                        );
                        ui.separator();
                    }

                    if bar.is_visible(StatusItem::Utc) {
                        let utc_str = format!(
                            "⏱ {}: {}",
                            tr(key::STATUSBAR_UTC, lang),
                            jiff::Timestamp::now().strftime("%H:%M:%S")
                        );
                        ui.label(
                            egui::RichText::new(utc_str)
                                .size(TEXT_CAPTION)
                                .monospace()
                                .color(palette.accent),
                        );
                        ui.separator();
                    }

                    if bar.is_visible(StatusItem::Cat) {
                        let label = if self.cat.connected {
                            egui::RichText::new("● CAT").strong().color(palette.success)
                        } else {
                            egui::RichText::new("○ CAT").color(palette.text_muted)
                        };
                        ui.label(label.size(TEXT_CAPTION));
                        ui.separator();
                    }

                    if bar.is_visible(StatusItem::Cluster) {
                        let label = if self.cluster.connected {
                            egui::RichText::new("● CLUSTER")
                                .strong()
                                .color(palette.success)
                        } else if self.cluster.connecting {
                            egui::RichText::new("● CLUSTER").color(palette.warning)
                        } else {
                            egui::RichText::new("○ CLUSTER").color(palette.text_muted)
                        };
                        ui.label(label.size(TEXT_CAPTION));
                        ui.separator();
                    }

                    crate::gui::upload_queue_view::status_item(self, ui);

                    // Globalny wskaźnik nadawania: tekst + kolor (nie tylko kolorem).
                    let stop = ui
                        .button(egui::RichText::new(tr(key::TX_STOP_BUTTON, lang)).strong())
                        .on_hover_text(tr(key::TX_STOP_HINT, lang));
                    if a11y::named(stop, tr(key::CMD_TX_STOP, lang)).clicked() {
                        self.stop_transmission(
                            crate::gui::ptt_input::PttActionSource::ScreenButton,
                        );
                    }
                    let receiving = format!("{} · RX", tr(key::TX_STATE_RECEIVE, lang));
                    self.tx_state_indicator(ui, &receiving, TEXT_BODY);
                    if let Some(countdown) = self.tx_watchdog_countdown(ui.ctx()) {
                        ui.label(
                            egui::RichText::new(countdown)
                                .size(TEXT_CAPTION)
                                .strong()
                                .color(palette.warning),
                        )
                        .on_hover_text(tr(key::TX_WATCHDOG_COUNTDOWN_HINT, lang));
                    }
                    ui.separator();

                    // Reszta szerokości należy do lewej strony.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        self.render_status_bar_left(ui);
                    });
                });
            });
        });
        let lang = self.gui.appearance.language;
        panel.response.context_menu(|ui| {
            if ui.button(tr(key::STATUSBAR_CUSTOMIZE_MENU, lang)).clicked() {
                self.gui.windows.show_status_bar_settings = true;
                ui.close();
            }
        });
    }

    /// Lewa strona paska statusu z priorytetami (patrz [`Self::render_status_bar`]).
    fn render_status_bar_left(&mut self, ui: &mut egui::Ui) {
        let lang = self.gui.appearance.language;
        let palette = ui.palette();
        let sep_w = ui.spacing().item_spacing.x * 2.0 + 8.0;
        let measure = |ui: &egui::Ui, text: &str, mono: bool| -> f32 {
            let font = if mono {
                egui::FontId::monospace(TEXT_CAPTION)
            } else {
                egui::FontId::proportional(TEXT_CAPTION)
            };
            ui.painter()
                .layout_no_wrap(text.to_owned(), font, palette.text_muted)
                .size()
                .x
        };

        // Treść elementów.
        let freq_mhz = self.cat.rig_state.frequency_hz as f64 / 1_000_000.0;
        let mut op_txt = format!(
            "📻 {:.3} MHz | {} | {}",
            freq_mhz,
            self.entry.live_band(),
            self.entry.live_mode()
        );
        if self.cat.vfo_split {
            op_txt.push_str(" | SPLIT");
        }
        let status_txt = self
            .gui
            .chrome
            .status_message
            .clone()
            .unwrap_or_else(|| tr(key::STATUS_READY_ALL_ACTIVE, lang).to_string());
        let rst_txt = format!("RST {} / {}", self.entry.rst_sent, self.entry.rst_rcvd);
        let prop_txt = self.solar.status_bar_text();
        let journal_txt = format!(
            "📁 {}: {} ({} QSO)",
            tr(key::STATUSBAR_LOG, lang).trim_end_matches(':'),
            self.active_journal.shown_name(lang),
            self.journal_len()
        );
        let prof_name = if self.config.station.name.is_empty() {
            &self.config.station.callsign
        } else {
            &self.config.station.name
        };
        let profile_txt = format!("🏷 {}: {}", tr(key::STATUSBAR_PROFILE, lang), prof_name);

        let operator_txt = self.operator_on_duty().map(|call| {
            format!(
                "👤 {}",
                Msg::new(key::ENTRY_CMD_OPERATOR)
                    .arg("call", call)
                    .text(lang)
            )
        });

        // Dobór wg priorytetu: częstotliwość i operator przy stacji (zawsze) → komunikat (skracany) →
        // dziennik → SFI → RST → profil. Wyświetlanie zachowuje naturalną kolejność.
        let bar = self.config.status_bar.clone();
        let mut budget = ui.available_width() - measure(ui, &op_txt, true) - sep_w;
        if let Some(text) = &operator_txt {
            budget -= measure(ui, text, false) + sep_w;
        }
        let msg_cap = (budget * 0.4).max(0.0);
        // Komunikat bywa skrócony (pełny jest w dymku), ale samo „Gotowy” bez miejsca się nie
        // pokazuje: nic nie wnosi.
        let msg_need = measure(ui, &status_txt, false);
        let idle = self.gui.chrome.status_message.is_none();
        let msg_width = if bar.is_visible(StatusItem::Message)
            && msg_cap >= STATUS_MESSAGE_MIN_WIDTH
            && !(idle && msg_need > msg_cap)
        {
            let w = msg_need.min(msg_cap);
            budget -= w + sep_w;
            Some(w)
        } else {
            None
        };
        let mut fits = |text: &str| -> bool {
            let need = measure(ui, text, false) + sep_w;
            if need <= budget {
                budget -= need;
                true
            } else {
                false
            }
        };
        let show_journal = bar.is_visible(StatusItem::Journal) && fits(&journal_txt);
        let show_prop = bar.is_visible(StatusItem::Solar) && fits(&prop_txt);
        let show_rst = bar.is_visible(StatusItem::Rst) && fits(&rst_txt);
        let show_profile = bar.is_visible(StatusItem::Profile) && fits(&profile_txt);

        ui.label(
            egui::RichText::new(op_txt)
                .size(TEXT_CAPTION)
                .monospace()
                .color(palette.accent),
        );
        if let Some(text) = operator_txt {
            ui.separator();
            ui.label(
                egui::RichText::new(text)
                    .size(TEXT_CAPTION)
                    .strong()
                    .color(palette.warning),
            );
        }
        // Kolejność wyświetlania wybiera użytkownik; brak miejsca usuwa elementy
        // według stałego priorytetu ustalonego wyżej.
        for item in bar.left_ordered() {
            match item {
                StatusItem::Message => {
                    if let Some(width) = msg_width {
                        ui.separator();
                        ui.scope(|ui| {
                            ui.set_max_width(width);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(status_txt.as_str())
                                        .size(TEXT_CAPTION)
                                        .color(palette.text_muted),
                                )
                                .truncate(),
                            );
                        });
                    }
                }
                StatusItem::Rst if show_rst => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(rst_txt.as_str())
                            .size(TEXT_CAPTION)
                            .monospace()
                            .color(palette.text_primary),
                    );
                }
                StatusItem::Solar if show_prop => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(prop_txt.as_str())
                            .size(TEXT_CAPTION)
                            .color(palette.text_muted),
                    );
                }
                StatusItem::Journal if show_journal => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(journal_txt.as_str())
                            .size(TEXT_CAPTION)
                            .color(palette.text_primary),
                    );
                }
                StatusItem::Profile if show_profile => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(profile_txt.as_str())
                            .size(TEXT_CAPTION)
                            .color(palette.text_muted),
                    );
                }
                _ => {}
            }
        }
    }

    /// Rysuje widoczne toasty (maks. kilka naraz, najstarszy u góry) i obsługuje ✖.
    pub(crate) fn render_toasts(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        self.gui.chrome.toasts.tick(now);
        let visible: Vec<(u64, crate::gui::state::ToastSeverity, String)> = self
            .gui
            .chrome
            .toasts
            .visible()
            .iter()
            .map(|t| (t.id, t.severity, t.message.clone()))
            .collect();
        let lang = self.gui.appearance.language;
        render_toast_live_regions(ctx, &visible, lang);
        if visible.is_empty() {
            return;
        }

        let mut dismissed: Option<u64> = None;
        egui::Area::new(egui::Id::new("status_toast_area"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -40.0))
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.vertical(|ui| {
                    for (id, severity, message) in &visible {
                        let accent = toast_accent(&palette, *severity);
                        egui::Frame::popup(ui.style())
                            .fill(palette.surface_bg)
                            .stroke(egui::Stroke::new(1.5_f32, accent))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(severity.icon())
                                            .size(TEXT_SUBHEADING)
                                            .strong()
                                            .color(accent),
                                    );
                                    ui.scope(|ui| {
                                        ui.set_max_width(TOAST_TEXT_MAX_WIDTH);
                                        let text = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(message)
                                                    .color(palette.text_primary),
                                            )
                                            .wrap(),
                                        );
                                        // `10B.1b` (`B-13`): ogłoszenie składane tylko
                                        // przy aktywnym AccessKit.
                                        crate::gui::a11y::live_text_with(
                                            &text,
                                            crate::gui::a11y::toast_live(*severity),
                                            || {
                                                crate::gui::a11y::toast_announcement(
                                                    *severity, message, lang,
                                                )
                                            },
                                        );
                                    });
                                    if crate::gui::a11y::named(
                                        ui.small_button("✖"),
                                        tr(key::TOAST_DISMISS, lang),
                                    )
                                    .on_hover_text(tr(key::TOAST_DISMISS, lang))
                                    .clicked()
                                    {
                                        dismissed = Some(*id);
                                    }
                                });
                            });
                        ui.add_space(SPACE_SM);
                    }
                });
            });
        if let Some(id) = dismissed {
            self.gui.chrome.toasts.dismiss(id);
        }
        // Wygasanie toastów wymaga odświeżenia także przy bezczynnym UI — dokładnie w chwili
        // wygaśnięcia najbliższego toastu (P-16), a nie stale co 500 ms. Bez toastów funkcja
        // kończy się wcześniej i nie zamawia żadnego odświeżenia.
        if let Some(wait) = self.gui.chrome.toasts.next_expiry_in(now) {
            ctx.request_repaint_after(wait);
        }
    }

    pub fn render_chrome_overlays(&mut self, ctx: &egui::Context) {
        // Pływające powiadomienia Toast: kolejka z ważnością, ikoną i ręcznym zamknięciem.
        self.render_toasts(ctx);

        // Podgląd raportów awarii z poprzednich sesji (D-36).
        self.render_crash_window(ctx);

        // Okno "O programie SPLogbook"
        if self.gui.chrome.show_about_window {
            let lang = self.gui.appearance.language;
            let mut is_open = self.gui.chrome.show_about_window;
            let mut close_req = false;
            egui::Window::new(tr(key::TAB_ABOUT, lang))
                .open(&mut is_open)
                .default_size([480.0, 340.0])
                .show(ctx, |ui| {
                    let palette = ui.palette();
                    ui.vertical_centered(|ui| {
                        ui.heading(
                            egui::RichText::new("📻 SPLogbook")
                                .size(24.0)
                                .color(palette.accent),
                        );
                        ui.label(
                            egui::RichText::new(tr(key::APP_ABOUT_SUBTITLE, lang))
                                .size(14.0)
                                .strong(),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(tr(key::APP_ABOUT_AUTHOR, lang))
                                .size(13.0)
                                .strong()
                                .color(palette.warning),
                        );
                        ui.label(
                            egui::RichText::new("E-mail: contact@splogbook.org")
                                .size(12.0)
                                .color(palette.accent),
                        );
                        ui.label(tr(key::APP_LICENSE, lang));
                        ui.add_space(12.0);
                        ui.label(tr(key::APP_ABOUT_DESC1, lang));
                        ui.label(tr(key::APP_ABOUT_DESC2, lang));
                        ui.add_space(10.0);
                        let diag_label = tr(key::APP_ABOUT_DIAGNOSTICS, lang);
                        egui::CollapsingHeader::new(diag_label).show(ui, |ui| {
                            let build_id = crate::core::build_info::BuildIdentity::current();
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_VERSION, lang));
                                ui.monospace(build_id.package_version);
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_COMMIT, lang));
                                ui.monospace(format!(
                                    "{} ({})",
                                    build_id.git_commit_short,
                                    if build_id.git_dirty { "dirty" } else { "clean" }
                                ));
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_CHANNEL_PROFILE, lang));
                                ui.monospace(format!(
                                    "{} / {}",
                                    build_id.channel.as_str(),
                                    build_id.profile.as_str()
                                ));
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_PLATFORM, lang));
                                ui.monospace(std::env::consts::OS);
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_ARCH, lang));
                                ui.monospace(std::env::consts::ARCH);
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_THEME, lang));
                                ui.monospace(self.gui.appearance.theme_preset.id());
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::APP_DIAG_DATA_DIR, lang));
                                ui.monospace(
                                    self.paths
                                        .config_file_path
                                        .parent()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_default(),
                                );
                            });
                            let copy_diag = tr(key::APP_DIAG_COPY_BTN, lang);
                            if ui.button(copy_diag).clicked() {
                                let info = format!(
                                    "SPLogbook {} (commit: {}, channel: {}, profile: {}) | OS: {} {} | Theme: {} | Config: {}",
                                    crate::core::build_info::BuildIdentity::current().package_version,
                                    crate::core::build_info::BuildIdentity::current().git_commit_short,
                                    crate::core::build_info::BuildIdentity::current().channel.as_str(),
                                    crate::core::build_info::BuildIdentity::current().profile.as_str(),
                                    std::env::consts::OS,
                                    std::env::consts::ARCH,
                                    self.gui.appearance.theme_preset.id(),
                                    self.paths.config_file_path.display()
                                );
                                ui.ctx().copy_text(info);
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                            close_req = true;
                        }
                    });
                });
            if close_req || !is_open {
                self.gui.chrome.show_about_window = false;
            }
        }

        // Paleta poleceń (Ctrl+Shift+P)
        crate::gui::command_palette::render_command_palette(self, ctx);

        // Dziennik zmian i sprawdzanie aktualizacji
        crate::gui::changelog::render_changelog_window(self, ctx);
        crate::gui::changelog::render_update_check_window(self, ctx);
        crate::gui::user_manual::render_user_manual_window(self, ctx);

        crate::gui::shortcuts_window::render_shortcuts_window(self, ctx);
        self.render_entry_commands_window(ctx);
        if self.gui.chrome.show_shortcuts_window {
            let lang = self.gui.appearance.language;
            let mut is_open = self.gui.chrome.show_shortcuts_window;
            let registry = self.gui.shortcuts.registry.clone();
            let mut change = false;
            egui::Window::new(format!("⌨ {}", tr(key::HELP_SHORTCUTS_TITLE, lang)))
                .open(&mut is_open)
                .default_size([600.0, 520.0])
                .resizable(true)
                .show(ctx, |ui| {
                    change = ui.button(tr(key::KEYS_OPEN, lang)).clicked();
                    ui.label(tr(key::KEYS_HUD_NOTE, lang));
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let rows = crate::gui::shortcuts::help_rows(&registry);
                        let palette = ui.palette();
                        for section in crate::gui::shortcuts::HelpSection::ALL {
                            let cat_title = tr(shortcut_section_key(section), lang);
                            let rows: Vec<(String, &str)> = rows
                                .iter()
                                .filter(|(s, _, _)| *s == section)
                                .map(|(_, action, keys)| {
                                    (keys.clone(), tr(shortcut_description_key(*action), lang))
                                })
                                .collect();

                            ui.add_space(6.0);
                            ui.heading(
                                egui::RichText::new(cat_title)
                                    .size(14.0)
                                    .strong()
                                    .color(palette.accent),
                            );
                            ui.separator();
                            egui::Grid::new(format!("shortcuts_grid_{cat_title}"))
                                .num_columns(2)
                                .spacing([20.0, 6.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    for (key, desc) in &rows {
                                        ui.monospace(
                                            egui::RichText::new(key.as_str())
                                                .strong()
                                                .color(palette.warning),
                                        );
                                        ui.label(*desc);
                                        ui.end_row();
                                    }
                                });
                        }
                    });
                });
            if change {
                self.open_shortcut_editor();
            }
            if !is_open || change {
                self.gui.chrome.show_shortcuts_window = false;
            }
        }

        // Legenda kolorów i statusów (niezależna od samego koloru — symbole + tekst)
        if self.gui.chrome.show_legend_window {
            let lang = self.gui.appearance.language;
            let mut is_open = self.gui.chrome.show_legend_window;
            egui::Window::new(tr(key::LEGEND_TITLE, lang))
                .open(&mut is_open)
                .default_size([480.0, 420.0])
                .show(ctx, |ui| {
                    let palette = ui.palette();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(tr(key::APP_COLORBLIND_NOTE, lang))
                                .italics()
                                .color(palette.text_muted),
                        );

                        ui.add_space(8.0);
                        let rows: [(egui::Color32, &str, &str, &str); 6] = [
                            (
                                palette.success,
                                "●",
                                tr(key::LEGEND_ROW_GREEN_NAME, lang),
                                tr(key::LEGEND_ROW_GREEN_DESC, lang),
                            ),
                            (
                                palette.warning,
                                "◐",
                                tr(key::LEGEND_ROW_AMBER_NAME, lang),
                                tr(key::LEGEND_ROW_AMBER_DESC, lang),
                            ),
                            (
                                palette.text_muted,
                                "○",
                                tr(key::LEGEND_ROW_GRAY_NAME, lang),
                                tr(key::LEGEND_ROW_GRAY_DESC, lang),
                            ),
                            (
                                palette.danger,
                                "⚠",
                                tr(key::LEGEND_ROW_RED_NAME, lang),
                                tr(key::LEGEND_ROW_RED_DESC, lang),
                            ),
                            (
                                palette.accent,
                                "ℹ",
                                tr(key::LEGEND_ROW_BLUE_NAME, lang),
                                tr(key::LEGEND_ROW_BLUE_DESC, lang),
                            ),
                            (
                                palette.accent_alt,
                                "◆",
                                tr(key::LEGEND_ROW_CYAN_NAME, lang),
                                tr(key::LEGEND_ROW_CYAN_DESC, lang),
                            ),
                        ];
                        egui::Grid::new("legend_grid")
                            .num_columns(4)
                            .spacing([12.0, 8.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (color, shape, name, desc) in rows {
                                    ui.label(egui::RichText::new(shape).color(color).size(18.0));
                                    ui.label(egui::RichText::new(name).strong().color(color));
                                    ui.label(egui::RichText::new("■").color(color).size(14.0));
                                    ui.label(egui::RichText::new(desc).color(palette.text_muted));
                                    ui.end_row();
                                }
                            });
                    });
                });
            if !is_open {
                self.gui.chrome.show_legend_window = false;
            }
        }
    }
}

/// Stałe regiony `live` toastów: treść = widoczne toasty danej pilności z ważnością słownie.
fn render_toast_live_regions(
    ctx: &egui::Context,
    visible: &[(u64, crate::gui::state::ToastSeverity, String)],
    lang: crate::core::i18n::Language,
) {
    use crate::gui::a11y;
    use egui::accesskit::Live;
    for (region_id, live) in [
        (TOAST_STATUS_POLITE_ID, Live::Polite),
        (TOAST_STATUS_ASSERTIVE_ID, Live::Assertive),
    ] {
        // `B-13`: treść regionu (dwa `Vec<String>` + `join`) tylko przy aktywnym AccessKit.
        a11y::status_region_with(ctx, egui::Id::new(region_id), live, || {
            visible
                .iter()
                .filter(|(_, severity, _)| a11y::toast_live(*severity) == live)
                .map(|(_, severity, message)| a11y::toast_announcement(*severity, message, lang))
                .collect::<Vec<_>>()
                .join("\n")
        });
    }
}
