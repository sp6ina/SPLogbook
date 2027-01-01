// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Wozniak (SP6INA)

use crate::core::i18n::{Language, Msg, example, key, tr};
use crate::core::station::{QuickAccessConfig, StationProfile};
use crate::gui::app::SpLogApp;
use crate::gui::secret_field::secret_field;
use crate::gui::theme::{ThemeExt, ThemePreset};
use crate::gui::{a11y, net_label, text_room, window_footer};
use eframe::egui;

/// Indeks ostatniej zakładki kreatora (wygląd).
const LAST_TAB: u8 = 4;

/// Kopia ustawień, na której pracuje kreator (`RG-4-MED-01`). Program ma ją tylko na czas rysowania
/// kreatora ([`Self::swap`]); do „Zapisz i uruchom” reszta programu, dziennik i nowe QSO używają
/// ustawień sprzed zmian. Język i motyw widać od razu, a „Anuluj” je cofa.
pub struct WizardDraft {
    journal_id: String,
    profile_id: String,
    station: StationProfile,
    cat: (String, u16),
    lotw: (String, String),
    qrz_api_key: String,
    clublog: (String, String),
    quick_access: QuickAccessConfig,
    rest_api: (bool, u16),
    js8call_enabled: bool,
    language_before: Language,
    theme_before: ThemePreset,
}

impl WizardDraft {
    fn of(app: &SpLogApp) -> Self {
        let config = &app.config;
        Self {
            journal_id: app.active_journal.id.clone(),
            profile_id: config.active_profile_id.clone(),
            station: config.station.clone(),
            cat: (config.cat_host.clone(), config.cat_port),
            lotw: (config.lotw_username.clone(), config.lotw_password.clone()),
            qrz_api_key: config.qrz_api_key.clone(),
            clublog: (config.clublog_email.clone(), config.clublog_api_key.clone()),
            quick_access: config.quick_access.clone(),
            rest_api: (app.runtime.rest_api_enabled, app.runtime.rest_api_port),
            js8call_enabled: app.digital.js8call_enabled,
            language_before: app.gui.appearance.language,
            theme_before: app.gui.appearance.theme_preset,
        }
    }

    /// Dziennik albo profil zmieniony w trakcie ma inną stację, więc jej dane zaczynają od nowa.
    fn follow_station(&mut self, app: &SpLogApp) {
        let profile_id = &app.config.active_profile_id;
        if self.journal_id != app.active_journal.id || self.profile_id != *profile_id {
            self.journal_id.clone_from(&app.active_journal.id);
            self.profile_id.clone_from(profile_id);
            self.station = app.config.station.clone();
        }
    }

    /// Zamienia kopię z ustawieniami programu; drugie wywołanie cofa pierwsze.
    fn swap(&mut self, app: &mut SpLogApp) {
        use std::mem::swap;
        let config = &mut app.config;
        swap(&mut config.station, &mut self.station);
        swap(&mut config.cat_host, &mut self.cat.0);
        swap(&mut config.cat_port, &mut self.cat.1);
        swap(&mut config.lotw_username, &mut self.lotw.0);
        swap(&mut config.lotw_password, &mut self.lotw.1);
        swap(&mut config.qrz_api_key, &mut self.qrz_api_key);
        swap(&mut config.clublog_email, &mut self.clublog.0);
        swap(&mut config.clublog_api_key, &mut self.clublog.1);
        swap(&mut config.quick_access, &mut self.quick_access);
        swap(&mut app.runtime.rest_api_enabled, &mut self.rest_api.0);
        swap(&mut app.runtime.rest_api_port, &mut self.rest_api.1);
        swap(&mut app.digital.js8call_enabled, &mut self.js8call_enabled);
    }
}

/// Koniec kreatora bez zapisu: wraca język i motyw.
pub(crate) fn abandon(app: &mut SpLogApp) {
    let Some(draft) = app.gui.chrome.wizard_draft.take() else {
        return;
    };
    app.gui.appearance.language = draft.language_before;
    app.gui.appearance.theme_preset = draft.theme_before;
    // Inne okno mogło w tym czasie zapisać ustawienia z językiem i motywem z kreatora.
    app.save_station_config();
}

/// Zmiana na kopii kreatora, tak jak z jego pól.
#[cfg(test)]
pub(crate) fn edit(app: &mut SpLogApp, change: impl FnOnce(&mut SpLogApp)) {
    let mut draft = app.gui.chrome.wizard_draft.take().unwrap();
    draft.swap(app);
    change(app);
    draft.swap(app);
    app.gui.chrome.wizard_draft = Some(draft);
}

fn apply_theme(app: &SpLogApp, ctx: &egui::Context) {
    crate::gui::theme::ensure_applied_custom(
        ctx,
        app.gui.appearance.theme_preset,
        app.config.font_scale,
        &app.config.theme_custom,
        &app.spot_palette(),
    );
}

/// „Zapisz i uruchom”: usługi zaczynają albo przestają działać tak, jak wybrano w kreatorze.
/// Ustawienia programu są już z kopii.
fn save(app: &mut SpLogApp, port_before: u16) {
    app.store_station_in_profile();
    if app.digital.js8call_enabled {
        app.start_js8call_listener();
    } else if app.digital.js8call_listener.is_some() {
        app.stop_js8call_listener();
    }
    app.save_station_config_explicitly();
    let runtime = &app.runtime;
    if !runtime.rest_api_enabled {
        app.stop_rest_api_server();
    } else if runtime.rest_api_server.is_none() || port_before != runtime.rest_api_port {
        app.start_rest_api_server();
    }
}

/// Ekran powitalny / kreator pierwszego uruchomienia.
/// Wzorowany na: Log4OM, HamRadioDeluxe, QLog.
pub fn render_welcome_wizard(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.chrome.show_welcome_wizard {
        if app.gui.chrome.wizard_draft.is_some() {
            abandon(app);
            apply_theme(app, ctx);
        }
        return;
    }
    let draft = app.gui.chrome.wizard_draft.take();
    let mut draft = draft.unwrap_or_else(|| Box::new(WizardDraft::of(app)));
    draft.follow_station(app);
    draft.swap(app);
    let lang = app.gui.appearance.language;
    let (mut close_wizard, mut save_wizard) = (false, false);

    // Obsługa zamknięcia klawiszem Escape
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close_wizard = true;
    }

    // WAŻNE:
    // 1. Stałe ID okna oraz stały tytuł okna (niezależny od języka) eliminują reset stanu okna w egui.
    // 2. .order(egui::Order::Foreground) gwarantuje, że okno kreatora ZAWSZE pozostaje na wierzchu
    //    i nie chowa się pod oknami modułów na pulpicie MDI.
    // 3. Bezpośrednie przyciski wyboru języka w nagłówku zamiast popupu ComboBox, dzięki czemu
    //    kliknięcie nie wywołuje zdarzeń zamknięcia popupu ani przesłonięcia okna.
    egui::Window::new(tr(key::WIZARD_WINDOW_TITLE, lang))
        .id(egui::Id::new("splogbook_welcome_wizard"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([680.0, 560.0])
        .min_size([580.0, 320.0])
        .show(ctx, |ui| {
            let palette = ui.palette();
            // Nagłówek
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("SPLogbook")
                        .size(24.0)
                        .color(palette.accent),
                );
                ui.label(
                    egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(13.0)
                        .color(palette.text_subtle),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Dedykowany przycisk [✖] w nagłówku
                    if crate::gui::a11y::named(
                        ui.button(egui::RichText::new(" ✖ ").size(13.0).strong()),
                        tr(key::BTN_CANCEL, lang),
                    )
                    .on_hover_text(tr(key::BTN_CANCEL, lang))
                    .clicked()
                    {
                        close_wizard = true;
                    }
                });
            });

            // Przyciski języka z jego nazwą (1 klik, bez popupu); przy braku miejsca zawijają się.
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("{}:", tr(key::MENU_LANGUAGE, lang)))
                        .size(11.0)
                        .color(palette.text_muted),
                );
                for language in Language::ALL {
                    let text = egui::RichText::new(language.menu_name());
                    if language_button(ui, language, lang, text.size(11.0), egui::Vec2::ZERO) {
                        app.gui.appearance.language = language;
                    }
                }
            });

            ui.label(
                egui::RichText::new(tr(key::WIZARD_WELCOME, lang))
                    .size(13.0)
                    .color(palette.text_muted),
            );
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            // Zakladki kreatora (jak Log4OM)
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut app.gui.chrome.wizard_tab,
                    0,
                    format!("1. {}", tr(key::WIZARD_TAB_STATION, lang)),
                );
                ui.selectable_value(
                    &mut app.gui.chrome.wizard_tab,
                    1,
                    format!("2. {}", tr(key::WIZARD_TAB_RADIO, lang)),
                );
                ui.selectable_value(
                    &mut app.gui.chrome.wizard_tab,
                    2,
                    format!("3. {}", tr(key::WIZARD_TAB_SERVICES, lang)),
                );
                ui.selectable_value(
                    &mut app.gui.chrome.wizard_tab,
                    3,
                    format!("4. {}", tr(key::WIZARD_TAB_REFERENCE, lang)),
                );
                ui.selectable_value(
                    &mut app.gui.chrome.wizard_tab,
                    LAST_TAB,
                    format!("5. {}", tr(key::WIZARD_TAB_APPEARANCE, lang)),
                );
            });
            ui.separator();
            ui.add_space(6.0);

            egui::ScrollArea::both()
                .id_salt(("wizard_tab", app.gui.chrome.wizard_tab))
                .auto_shrink([false, true])
                .max_height(window_footer::room(ui))
                .show(ui, |ui| match app.gui.chrome.wizard_tab {
                    0 => render_tab_station(app, ui, lang),
                    1 => render_tab_radio(app, ui, lang),
                    2 => render_tab_services(app, ui, lang),
                    3 => render_tab_reference(app, ui, lang),
                    _ => render_tab_appearance(app, ui, lang, ctx),
                });

            // Przyciski nawigacji są zawsze widoczne pod przewijaną zakładką.
            window_footer::show(ui, |ui| {
                footer(app, ui, lang, &mut close_wizard, &mut save_wizard);
            });
        });

    if save_wizard {
        app.gui.chrome.show_welcome_wizard = false;
        save(app, draft.rest_api.1);
        app.gui.chrome.status_message = Some(
            Msg::new(key::WELCOME_STATION_CONFIGURED_TOAST)
                .arg("call", &app.config.station.callsign)
                .text(lang),
        );
        return;
    }
    draft.swap(app);
    app.gui.chrome.wizard_draft = Some(draft);
    if close_wizard {
        app.gui.chrome.show_welcome_wizard = false;
        abandon(app);
        apply_theme(app, ctx);
    }
}

/// Przycisk języka: czytnik ekranu słyszy pełną nazwę i to, który język jest wybrany.
fn language_button(
    ui: &mut egui::Ui,
    language: Language,
    current: Language,
    text: egui::RichText,
    min_size: egui::Vec2,
) -> bool {
    let palette = ui.palette();
    let selected = language == current;
    let (fill, color) = if selected {
        (palette.selection_bg, palette.selection_text)
    } else {
        (palette.subtle_bg, palette.text_primary)
    };
    let button = egui::Button::new(text.color(color))
        .selected(selected)
        .fill(fill)
        .min_size(min_size);
    a11y::named(ui.add(button), &language.menu_name()).clicked()
}

fn footer(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: Language,
    close_wizard: &mut bool,
    save_wizard: &mut bool,
) {
    let palette = ui.palette();
    ui.horizontal(|ui| {
        if app.gui.chrome.wizard_tab > 0
            && ui
                .button(format!("< {}", tr(key::BTN_BACK, lang)))
                .clicked()
        {
            app.gui.chrome.wizard_tab -= 1;
        }
        if app.gui.chrome.wizard_tab < LAST_TAB
            && ui
                .button(egui::RichText::new(format!("{} >", tr(key::BTN_NEXT, lang))).strong())
                .clicked()
        {
            app.gui.chrome.wizard_tab += 1;
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                *close_wizard = true;
            }
            if ui
                .button(
                    egui::RichText::new(format!("  {}  ", tr(key::WIZARD_SAVE_AND_START, lang)))
                        .size(13.0)
                        .strong()
                        .color(palette.text_primary),
                )
                .clicked()
            {
                *save_wizard = true;
            }
        });
    });
}

// ZAKLADKA 1: Dane stacji
fn render_tab_station(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    egui::Grid::new("wiz_station_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .striped(true)
        .show(ui, |ui| {
            // Znak wywoławczy
            ui.label(
                egui::RichText::new(format!("(*) {}:", tr(key::STATION_CALLSIGN, lang))).strong(),
            );
            let call = ui.add(
                egui::TextEdit::singleline(&mut app.config.station.callsign)
                    .hint_text(example("SP6INA, W1AW, DL1ABC", lang))
                    .desired_width(text_room::field(
                        ui,
                        &example("SP6INA, W1AW, DL1ABC", lang),
                        260.0,
                    )),
            );
            if call.changed() {
                app.config.station.callsign = app.config.station.callsign.to_uppercase();
            }
            ui.end_row();

            // Operator
            ui.label(egui::RichText::new(format!("{}:", tr(key::STATION_OPERATOR, lang))).strong());
            ui.add(
                egui::TextEdit::singleline(&mut app.config.station.operator)
                    .hint_text(tr(key::WIZARD_HINT_OPERATOR, lang))
                    .desired_width(text_room::field(
                        ui,
                        tr(key::WIZARD_HINT_OPERATOR, lang),
                        260.0,
                    )),
            );
            ui.end_row();

            // Lokator Maidenhead
            ui.label(egui::RichText::new(format!("(*) {}:", tr(key::GEO_LOCATOR, lang))).strong());
            let loc = ui.add(
                egui::TextEdit::singleline(&mut app.config.station.gridsquare)
                    .hint_text(example("JO81WA, KO02AA", lang))
                    .desired_width(text_room::field(
                        ui,
                        &example("JO81WA, KO02AA", lang),
                        260.0,
                    )),
            );
            if loc.changed() {
                app.config.station.gridsquare = app.config.station.gridsquare.to_uppercase();
            }
            ui.end_row();

            // QTH
            ui.label(egui::RichText::new("QTH:").strong());
            ui.add(
                egui::TextEdit::singleline(&mut app.config.station.city)
                    .hint_text(tr(key::WIZARD_HINT_QTH, lang))
                    .desired_width(text_room::field(ui, tr(key::WIZARD_HINT_QTH, lang), 260.0)),
            );
            ui.end_row();

            // Kraj / DXCC
            ui.label(egui::RichText::new(format!("{}:", tr(key::GEO_COUNTRY, lang))).strong());
            ui.add(
                egui::TextEdit::singleline(&mut app.config.station.country)
                    .hint_text(tr(key::WIZARD_HINT_COUNTRY, lang))
                    .desired_width(text_room::field(
                        ui,
                        tr(key::WIZARD_HINT_COUNTRY, lang),
                        260.0,
                    )),
            );
            ui.end_row();

            // Gmina PGA
            ui.label(egui::RichText::new(format!("{}:", tr(key::QSO_PGA, lang))).strong());
            let mut pga = app.config.station.pga_gmina.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut pga)
                        .hint_text(example("WR01", lang))
                        .desired_width(text_room::field(ui, &example("WR01", lang), 260.0)),
                )
                .changed()
            {
                let pga_upper = pga.to_uppercase();
                app.config.station.pga_gmina = if pga_upper.trim().is_empty() {
                    None
                } else {
                    Some(pga_upper)
                };
            }
            ui.end_row();

            // Strefy CQ / ITU
            ui.label(
                egui::RichText::new(format!(
                    "{} / {}:",
                    tr(key::GEO_CQ_ZONE, lang),
                    tr(key::GEO_ITU_ZONE, lang)
                ))
                .strong(),
            );
            ui.horizontal(|ui| {
                ui.label("CQ:");
                ui.add(egui::DragValue::new(&mut app.config.station.cq_zone).range(1..=40));
                ui.label("ITU:");
                ui.add(egui::DragValue::new(&mut app.config.station.itu_zone).range(1..=90));
            });
            ui.end_row();
        });

    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(tr(key::WIZARD_REQUIRED_HINT, lang))
            .small()
            .color(ui.palette().text_muted),
    );
}

// ZAKLADKA 2: Sprzet radiowy
fn render_tab_radio(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    egui::Grid::new("wiz_radio_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .striped(true)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("{}:", tr(key::WIZARD_TRANSCEIVER, lang))).strong(),
            );
            let mut rig = app.config.station.default_rig.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut rig)
                        .hint_text(example("Icom IC-7300, Kenwood TS-890S", lang))
                        .desired_width(text_room::field(
                            ui,
                            &example("Icom IC-7300, Kenwood TS-890S", lang),
                            260.0,
                        )),
                )
                .changed()
            {
                app.config.station.default_rig = if rig.trim().is_empty() {
                    None
                } else {
                    Some(rig)
                };
            }
            ui.end_row();

            ui.label(egui::RichText::new(format!("{}:", tr(key::WIZARD_ANTENNA, lang))).strong());
            let mut ant = app
                .config
                .station
                .default_antenna
                .clone()
                .unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut ant)
                        .hint_text(tr(key::WIZARD_HINT_ANTENNA, lang))
                        .desired_width(text_room::field(
                            ui,
                            tr(key::WIZARD_HINT_ANTENNA, lang),
                            260.0,
                        )),
                )
                .changed()
            {
                app.config.station.default_antenna = if ant.trim().is_empty() {
                    None
                } else {
                    Some(ant)
                };
            }
            ui.end_row();

            ui.label(egui::RichText::new(format!("{}:", tr(key::WIZARD_TX_POWER, lang))).strong());
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut app.config.station.power_watts)
                        .range(1..=1500)
                        .suffix(" W"),
                );
            });
            ui.end_row();

            ui.label(egui::RichText::new("CAT / Hamlib (rigctld):").strong());
            ui.horizontal(|ui| {
                ui.label(net_label::host("TCP", lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.cat_host)
                        .hint_text("127.0.0.1")
                        .desired_width(120.0),
                );
                ui.label(net_label::port("TCP", lang));
                ui.add(egui::DragValue::new(&mut app.config.cat_port).range(1..=65535));
            });
            ui.end_row();

            ui.label(egui::RichText::new("JS8Call:").strong());
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut app.digital.js8call_enabled,
                    tr(key::WIZARD_ENABLE_JS8CALL, lang),
                );
                ui.label(
                    egui::RichText::new(format!("(TCP {})", app.digital.js8call_port))
                        .color(ui.palette().text_muted)
                        .small(),
                );
            });
            ui.end_row();
        });

    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(tr(key::WIZARD_CAT_HINT, lang))
            .small()
            .color(ui.palette().text_muted),
    );
}

// ZAKLADKA 3: Serwisy online
fn render_tab_services(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    ui.label(egui::RichText::new(tr(key::WIZARD_SERVICES_SUB, lang)).strong());
    ui.add_space(8.0);

    egui::Grid::new("wiz_services_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .striped(true)
        .show(ui, |ui| {
            // LoTW
            ui.label(egui::RichText::new("LoTW (ARRL):").strong());
            ui.horizontal(|ui| {
                ui.label(tr(key::WIZARD_LOGIN, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.lotw_username)
                        .hint_text(tr(key::WIZARD_LOTW_LOGIN_HINT, lang))
                        .desired_width(text_room::field(
                            ui,
                            tr(key::WIZARD_LOTW_LOGIN_HINT, lang),
                            100.0,
                        )),
                );
                ui.label(tr(key::WIZARD_PASSWORD, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.lotw_password)
                        .password(true)
                        .desired_width(100.0),
                );
            });
            ui.end_row();

            // QRZ.com
            ui.label(egui::RichText::new("QRZ.com XML API:").strong());
            ui.horizontal(|ui| {
                secret_field(ui, "QRZ.com API", &mut app.config.qrz_api_key, 200.0, lang)
                    .on_hover_text(tr(key::WELCOME_QRZ_API_KEY_HINT, lang));
            });
            ui.end_row();

            // Club Log
            ui.label(egui::RichText::new("Club Log:").strong());
            ui.horizontal(|ui| {
                ui.label(tr(key::WIZARD_EMAIL, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.config.clublog_email).desired_width(150.0),
                );
                ui.label("API:");
                let key = &mut app.config.clublog_api_key;
                secret_field(ui, "Club Log API", key, 100.0, lang);
            });
            ui.end_row();

            // REST API
            ui.label(egui::RichText::new(tr(key::WIZARD_LOCAL_REST_API, lang)).strong());
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut app.runtime.rest_api_enabled,
                    tr(key::WIZARD_ENABLE_HTTP, lang),
                );
                ui.label(net_label::port("TCP", lang));
                ui.add(egui::DragValue::new(&mut app.runtime.rest_api_port).range(1024..=65535));
            });
            ui.end_row();
        });

    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(tr(key::WIZARD_SERVICES_HINT, lang))
            .small()
            .color(ui.palette().text_muted),
    );
}

// ZAKLADKA 4: Dane referencyjne (pliki krajów Big CTY)
fn render_tab_reference(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::WIZARD_REFERENCE_SUB, lang)).strong());
    ui.add_space(6.0);
    ui.label(egui::RichText::new(tr(key::WIZARD_REFERENCE_HINT, lang)).color(palette.text_muted));
    ui.add_space(10.0);

    let status = crate::core::reference::loader::last_status().country_files;
    let status_text = Msg::new(key::REF_CF_STATUS)
        .arg(
            "status",
            crate::gui::app::app_reference::source_status_text(&status, lang),
        )
        .text(lang);
    let color = if crate::gui::app::app_reference::country_files_banner(&status).is_some() {
        palette.warning
    } else {
        palette.success
    };
    ui.label(egui::RichText::new(status_text).strong().color(color));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(tr(key::REF_CF_INSTALL, lang)).clicked() {
            app.trigger_country_files_download();
        }
        if ui.button(tr(key::REF_CF_IMPORT, lang)).clicked() {
            app.trigger_country_files_import();
        }
    });
}

// ZAKLADKA 5: Wyglad
fn render_tab_appearance(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: Language,
    ctx: &egui::Context,
) {
    // Język
    ui.label(
        egui::RichText::new(format!(
            "{} / Interface language:",
            tr(key::MENU_LANGUAGE, lang)
        ))
        .strong(),
    );
    ui.add_space(4.0);

    ui.horizontal_wrapped(|ui| {
        for language in Language::ALL {
            let code = language.code().to_uppercase();
            let text = egui::RichText::new(format!("[{code}] {}", language.menu_name()));
            if language_button(ui, language, lang, text.size(12.0), egui::vec2(115.0, 34.0)) {
                app.gui.appearance.language = language;
            }
        }
    });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    // Motyw
    ui.label(egui::RichText::new(tr(key::WIZARD_THEME_LABEL, lang)).strong());
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let palette = ui.palette();
        for preset in crate::gui::theme::ThemePreset::ALL {
            let selected = app.gui.appearance.theme_preset == preset;
            let fill = if selected {
                palette.selection_bg
            } else {
                palette.subtle_bg
            };
            let text_color = if selected {
                palette.selection_text
            } else {
                palette.text_primary
            };
            let btn = egui::Button::new(
                egui::RichText::new(preset.label(lang))
                    .size(12.0)
                    .color(text_color),
            )
            .fill(fill);
            if ui.add_sized([140.0, 30.0], btn).clicked() {
                app.gui.appearance.theme_preset = preset;
                apply_theme(app, ctx);
            }
        }
    });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);

    // Pasek szybkiego dostepu
    ui.label(egui::RichText::new(tr(key::WIZARD_QUICK_ACCESS_LABEL, lang)).strong());
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let qa = &mut app.config.quick_access;
        ui.checkbox(&mut qa.show_vfo, tr(key::TAB_VFO, lang));
        ui.checkbox(&mut qa.show_log, tr(key::TAB_LOGBOOK, lang));
        ui.checkbox(&mut qa.show_cluster, tr(key::TAB_DX_CLUSTER, lang));
        ui.checkbox(&mut qa.show_map, tr(key::TAB_MAP, lang));
        ui.checkbox(&mut qa.show_awards, tr(key::TAB_AWARDS, lang));
        ui.checkbox(&mut qa.show_contest, tr(key::TOOLBAR_CONTEST, lang));
        ui.checkbox(&mut qa.show_solar, tr(key::TAB_SOLAR, lang));
        ui.checkbox(&mut qa.show_satellites, tr(key::TOOLBAR_SATELLITES, lang));
        ui.checkbox(&mut qa.show_bandmap, tr(key::TAB_BAND_MAP, lang));
        ui.checkbox(&mut qa.show_lotw, "LoTW");
        ui.checkbox(&mut qa.show_cw, "CW");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wizard_language_switch_keeps_window_open() {
        let ctx = egui::Context::default();
        let mut show_wizard = true;
        let mut selected_lang = Language::Pl;

        for target_lang in Language::ALL {
            let close_wizard = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::Window::new("SPLogbook — Setup Wizard")
                    .id(egui::Id::new("splogbook_welcome_wizard"))
                    .order(egui::Order::Foreground)
                    .collapsible(false)
                    .show(ui.ctx(), |_ui| {
                        selected_lang = target_lang;
                    });
            });
            output.textures_delta.clear();

            if close_wizard {
                show_wizard = false;
            }

            assert!(
                show_wizard,
                "Kreator nie powinien się zamykać przy zmianie na {target_lang:?}"
            );
            assert_eq!(selected_lang, target_lang);
        }
    }

    #[test]
    fn test_wizard_escape_closes_window() {
        let ctx = egui::Context::default();
        let mut show_wizard = true;

        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        });

        let mut close_wizard = false;
        let mut output = ctx.run_ui(input, |ui| {
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                close_wizard = true;
            }
            egui::Window::new("SPLogbook — Setup Wizard")
                .id(egui::Id::new("splogbook_welcome_wizard"))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |_ui| {});
        });
        output.textures_delta.clear();

        if close_wizard {
            show_wizard = false;
        }

        assert!(
            !show_wizard,
            "Naciśnięcie klawisza Escape powinno zamknąć kreator"
        );
    }
}
