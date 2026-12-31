// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use eframe::egui;

use crate::cat::config::{
    CatStationConfig, ElecraftBackendConfig, ElecraftTransportConfig, FlexRadioBackendConfig,
    FlexRadioConnectionConfig, FlrigBackendConfig, HamlibBackendConfig, IcomBackendConfig,
    KenwoodBackendConfig, KenwoodTransportConfig, RigBackendConfig, RigConfig, RigTargetConfig,
    TciBackendConfig, YaesuBackendConfig,
};
use crate::cat::hamlib_tools::{self, DaemonHint, DaemonLookupKey, HamlibDaemon};
use crate::cat::native::kenwood::lan::{kns_login_limit, kns_login_text_fits};
use crate::cat::probe::RigProbeRunner;
use crate::cat::rig::RigError;
use crate::cat::rig_models::search_rig_models_by_mfg;
use crate::cat::routing::RigId;
use crate::cat::service::RigServiceState;
use crate::cat::tx_arbiter::{TxArbiterState, redact_sensitive_info};
use crate::core::cat_config::KnsLogin;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::profile_links::CatSettings;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::net_label;
use crate::gui::secret_field::secret_field;
use crate::gui::state::CatConnection;
use crate::gui::theme::ThemeExt;
use crate::gui::window_footer;

type ProbeOutcome = Result<crate::cat::backend::RigProbeResult, RigError>;

/// Podręczny bufor wariantów konfiguracji backendu w formularzu UI,
/// zapobiegający utracie niezapisanych danych podczas przełączania typu backendu.
#[derive(Debug, Clone, Default)]
pub struct FormVariantCache {
    pub hamlib: Option<HamlibBackendConfig>,
    pub flrig: Option<FlrigBackendConfig>,
    pub tci: Option<TciBackendConfig>,
    pub icom: Option<IcomBackendConfig>,
    pub kenwood: Option<KenwoodBackendConfig>,
    pub yaesu: Option<YaesuBackendConfig>,
    pub elecraft: Option<ElecraftBackendConfig>,
    pub flexradio: Option<FlexRadioBackendConfig>,
    pub rig_cache:
        std::collections::HashMap<crate::cat::routing::RigId, crate::cat::hamlib::RigState>,
}

impl FormVariantCache {
    pub fn save(&mut self, backend: &RigBackendConfig) {
        match backend {
            RigBackendConfig::Hamlib(cfg) => self.hamlib = Some(cfg.clone()),
            RigBackendConfig::Flrig(cfg) => self.flrig = Some(cfg.clone()),
            RigBackendConfig::Tci(cfg) => self.tci = Some(cfg.clone()),
            RigBackendConfig::Icom(cfg) => self.icom = Some(cfg.clone()),
            RigBackendConfig::Kenwood(cfg) => self.kenwood = Some(cfg.clone()),
            RigBackendConfig::Yaesu(cfg) => self.yaesu = Some(cfg.clone()),
            RigBackendConfig::Elecraft(cfg) => self.elecraft = Some(cfg.clone()),
            RigBackendConfig::FlexRadio(cfg) => self.flexradio = Some(cfg.clone()),
        }
    }

    pub fn restore_or_default(&self, tag: &str) -> RigBackendConfig {
        match tag {
            "flrig" => RigBackendConfig::Flrig(self.flrig.clone().unwrap_or_default()),
            "tci" => RigBackendConfig::Tci(self.tci.clone().unwrap_or_default()),
            "icom" => RigBackendConfig::Icom(self.icom.clone().unwrap_or_default()),
            "kenwood" => RigBackendConfig::Kenwood(self.kenwood.clone().unwrap_or_default()),
            "yaesu" => RigBackendConfig::Yaesu(self.yaesu.clone().unwrap_or_default()),
            "elecraft" => RigBackendConfig::Elecraft(self.elecraft.clone().unwrap_or_default()),
            "flexradio" => RigBackendConfig::FlexRadio(self.flexradio.clone().unwrap_or_default()),
            // Hamlib oraz domyślny fallback
            _ => RigBackendConfig::Hamlib(self.hamlib.clone().unwrap_or_default()),
        }
    }
}

/// Pole portu. W czasie pisania trzyma wpisany tekst, więc da się je wyczyścić i wpisać od nowa.
fn port_field(ui: &mut egui::Ui, label: &egui::Response, port: &mut u16) {
    let id = ui.make_persistent_id(("port_field", label.id));
    let typed = ui.data(|data| data.get_temp::<String>(id));
    let typing = ui.memory(|memory| memory.has_focus(id));
    let mut text = typed.filter(|_| typing).unwrap_or_else(|| port.to_string());
    let edit = egui::TextEdit::singleline(&mut text).id(id);
    let field = a11y::labelled(ui.add(edit.desired_width(60.0)), label);
    if field.changed()
        && let Ok(typed @ 1..) = text.trim().parse()
    {
        *port = typed;
    }
    // Fokus przed `data_mut`: pytanie o niego w środku czekałoby na tę samą blokadę.
    let focused = field.has_focus();
    ui.data_mut(|data| {
        if focused {
            data.insert_temp(id, text);
        } else {
            data.remove::<String>(id);
        }
    });
}

/// Nazwa modelu z katalogu Hamliba dla numeru modelu z ustawień radia.
pub(crate) fn hamlib_model_name(rig_model: &str) -> Option<String> {
    let id = rig_model.trim().parse().ok()?;
    let model = crate::cat::rig_models::find_rig_by_id(id)?;
    Some(format!("{} {}", model.mfg, model.model))
}

/// Kończy edycję ustawień CAT, także gdy okno zamknął `Esc` albo koniec programu. Poprawne
/// zmiany zostają, a przy błędnych wracają poprzednie ustawienia i operator się o tym dowiaduje.
pub(crate) fn end_cat_settings_edit(app: &mut SpLogApp) {
    app.cat.removing_rig = None;
    let Some(saved) = app.cat.saved_settings.take() else {
        return;
    };
    if CatSettings::of(&app.config) == *saved {
        return;
    }
    let lang = app.gui.appearance.language;
    let station = app.config.cat_station.clone().unwrap_or_default();
    if let Some(fault) = save_fault(app, &station, lang) {
        saved.write_to(&mut app.config);
        app.cat.selected_rig_idx = 0;
        app.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Warning,
            Msg::new(key::CAT_SETTINGS_NOT_SAVED)
                .arg("reason", fault)
                .text(lang),
        );
    }
}

pub fn render_cat_settings_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.windows.show_cat_settings_window {
        if app.cat.saved_settings.is_some() {
            end_cat_settings_edit(app);
            app.save_station_config();
        }
        return;
    }

    let lang = app.gui.appearance.language;
    let mut is_open = app.gui.windows.show_cat_settings_window;
    let mut close_req = false;
    // Usługę CAT uruchamia dopiero `finish_cat_settings_frame`, po przywróceniu
    // `app.config.cat_station`: przy wyjętym `cat_station` `start_cat_service()` migrowałby
    // konfigurację legacy (radio wyłączone przy rozłączonym CAT, pusty `RigHub`).
    let mut cat_request = CatServiceRequest::None;

    // 1. Upewnij się, że cat_station istnieje i zawiera co najmniej jeden wpis
    if app.config.cat_station.is_none() {
        let mut temp_cfg = app.build_app_config();
        let _ = crate::cat::config::migrate_legacy_cat_config(&mut temp_cfg);
        app.config.cat_station = temp_cfg.cat_station;
    }
    if app.config.cat_station.is_none() {
        app.config.cat_station = Some(CatStationConfig::default());
    }
    if app.cat.saved_settings.is_none() {
        app.cat.saved_settings = Some(Box::new(CatSettings::of(&app.config)));
    }
    let mut station_cfg = app.config.cat_station.take().unwrap_or_default();
    if station_cfg.rigs.is_empty() {
        let default_id = RigId::new("rig-1").unwrap_or_else(|_| RigId::hub());
        station_cfg.rigs.push(RigConfig {
            id: default_id.clone(),
            enabled: true,
            display_name: "Transceiver 1".to_string(),
            poll_interval_ms: 250,
            command_timeout_ms: 2000,
            backend: RigBackendConfig::Hamlib(HamlibBackendConfig::default()),
        });
        station_cfg.active_rx = Some(RigTargetConfig::rig_only(default_id));
    }

    let mut current_idx = app.cat.selected_rig_idx.min(station_cfg.rigs.len() - 1);

    // Snapshot z CatRuntime dla stanu cyklu życia i telemetrii
    let cat_snap = app.cat.runtime.snapshot();
    let selected_rig_id = station_cfg.rigs[current_idx].id.clone();
    let svc_snap = cat_snap.rigs.get(&selected_rig_id).cloned();

    egui::Window::new(
        egui::RichText::new(format!("📻 {}", tr(key::CAT_SETTINGS_TITLE, lang)))
            .size(14.0)
            .strong(),
    )
    .open(&mut is_open)
    .default_size([720.0, 640.0])
    .min_size([520.0, 480.0])
    .resizable(true)
    .show(ctx, |ui| {
        let palette = ui.palette();
        // Przewijane są ustawienia; „Zapisz” i „Zamknij” są zawsze widoczne pod nimi.
        let settings = egui::ScrollArea::vertical().max_height(window_footer::room(ui));
        settings.show(ui, |ui| {
            ui.vertical(|ui| {
                // Wybór radia oraz kontrola Active RX / Active TX
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(tr(key::CAT_SETTINGS_RADIO_LABEL, lang)).strong(),
                        );
                        for (idx, r) in station_cfg.rigs.iter().enumerate() {
                            let is_selected = idx == current_idx;
                            let display_label = if r.display_name.is_empty() {
                                r.id.as_str()
                            } else {
                                &r.display_name
                            };
                            if ui.selectable_label(is_selected, display_label).clicked() {
                                app.cat.selected_rig_idx = idx;
                            }
                        }

                        if station_cfg.rigs.len() < 2 && ui.button("+ 2").clicked() {
                            let new_id = RigId::new("rig-2").unwrap_or_else(|_| RigId::hub());
                            station_cfg.rigs.push(RigConfig {
                                id: new_id,
                                enabled: true,
                                display_name: "Transceiver 2".to_string(),
                                poll_interval_ms: 250,
                                command_timeout_ms: 2000,
                                backend: RigBackendConfig::Hamlib(HamlibBackendConfig::default()),
                            });
                            app.cat.selected_rig_idx = station_cfg.rigs.len() - 1;
                        }

                        if station_cfg.rigs.len() > 1
                            && current_idx > 0
                            && crate::gui::a11y::named(ui.button("🗑"), tr(key::BTN_DELETE, lang))
                                .on_hover_text(tr(key::BTN_DELETE, lang))
                                .clicked()
                        {
                            let id = station_cfg.rigs[current_idx].id.clone();
                            app.cat.removing_rig = Some(id);
                        }
                    });

                    // Usunięcia nie da się cofnąć, a z radiem znika jego hasło.
                    let asked = app.cat.removing_rig.as_ref();
                    if current_idx > 0 && asked == Some(&station_cfg.rigs[current_idx].id) {
                        let rig = &station_cfg.rigs[current_idx];
                        let login = app.config.kenwood_lan_logins.contains_key(&rig.id);
                        let answer = render_remove_question(ui, rig, login, lang);
                        if answer.is_some() {
                            app.cat.removing_rig = None;
                        }
                        if answer == Some(true) {
                            let removed = station_cfg.rigs.remove(current_idx);
                            station_cfg.tx_watchdog_secs.remove(&removed.id);
                            app.config.kenwood_lan_logins.remove(&removed.id);
                            app.cat.hamlib.connections.remove(&removed.id);
                            app.cat.probed_rig.take_if(|probed| probed.id == removed.id);
                            // Dalsza część tej klatki pokazuje już poprzednie radio.
                            current_idx -= 1;
                            app.cat.selected_rig_idx = current_idx;
                            let gone = |target: &mut RigTargetConfig| target.rig_id == removed.id;
                            // Radio do nadawania wybiera tylko operator.
                            station_cfg.active_tx.take_if(gone);
                            if station_cfg.active_rx.take_if(gone).is_some() {
                                let id = station_cfg.rigs[current_idx].id.clone();
                                station_cfg.active_rx = Some(RigTargetConfig::rig_only(id));
                            }
                        }
                    }

                    ui.horizontal(|ui| {
                        let selected_id = &station_cfg.rigs[current_idx].id;
                        let is_current_rx = station_cfg
                            .active_rx
                            .as_ref()
                            .is_some_and(|t| &t.rig_id == selected_id);
                        if ui
                            .selectable_label(
                                is_current_rx,
                                format!("🎧 {}", tr(key::CAT_SETTINGS_ACTIVE_RX, lang)),
                            )
                            .clicked()
                            && !is_current_rx
                        {
                            station_cfg.active_rx =
                                Some(RigTargetConfig::rig_only(selected_id.clone()));
                        }

                        let is_current_tx = station_cfg
                            .active_tx
                            .as_ref()
                            .is_some_and(|t| &t.rig_id == selected_id);
                        let is_arbiter_busy = matches!(
                            cat_snap.tx_state,
                            TxArbiterState::Requesting { .. }
                                | TxArbiterState::Owned { .. }
                                | TxArbiterState::Releasing { .. }
                        );
                        let tx_btn = ui.add_enabled(
                            !is_arbiter_busy || is_current_tx,
                            egui::Button::new(format!(
                                "🎤 {}",
                                tr(key::CAT_SETTINGS_ACTIVE_TX, lang)
                            ))
                            .selected(is_current_tx),
                        );
                        if is_arbiter_busy && !is_current_tx {
                            tx_btn
                                .on_disabled_hover_text(tr(key::CAT_SETTINGS_ACTIVE_TX_BUSY, lang));
                        } else if tx_btn.clicked() {
                            if is_current_tx {
                                station_cfg.active_tx = None;
                            } else {
                                station_cfg.active_tx =
                                    Some(RigTargetConfig::rig_only(selected_id.clone()));
                            }
                        }
                    });
                });

                ui.add_space(2.0);

                let rig_id = station_cfg.rigs[current_idx].id.clone();
                let mut watchdog_secs = station_cfg.tx_watchdog(&rig_id).as_secs() as u32;
                {
                    let rig = &mut station_cfg.rigs[current_idx];

                    // Pasek statusu połączenia i cyklu życia (Lifecycle Status Bar)
                    if render_lifecycle_status_bar(app, ui, rig, svc_snap.as_ref(), &cat_snap, lang)
                    {
                        prepare_rig_for_connect(app, rig);
                        cat_request = CatServiceRequest::Connect;
                    }

                    ui.separator();

                    // Krok 1: Wybór backendu (Rodzaj integracji)
                    render_backend_kind_selector(app, ui, rig, lang);

                    ui.add_space(4.0);

                    // Krok 2: Dynamiczny formularz specyficzny dla wybranego backendu
                    render_backend_form(app, ui, rig, lang);

                    ui.add_space(4.0);

                    // Krok 3: Parametry odpytywania (Poll Rate)
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}:", tr(key::CAT_POLL_RATE, lang)));
                            a11y::named(
                                ui.add(
                                    egui::DragValue::new(&mut rig.poll_interval_ms)
                                        .range(50..=2000)
                                        .suffix(" ms"),
                                ),
                                tr(key::CAT_POLL_RATE, lang),
                            );
                            ui.label(
                                egui::RichText::new(tr(key::CAT_SETTINGS_POLL_RANGE, lang))
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        });
                        render_tx_watchdog_setting(ui, &mut watchdog_secs, lang);
                    });

                    ui.add_space(4.0);

                    // Krok 4: Bezpieczny, Read-Only Probe
                    render_probe_section(app, ui, rig, lang);
                }
                station_cfg.set_tx_watchdog_secs(&rig_id, watchdog_secs);

                ui.add_space(4.0);

                // Krok 5: Prezentacja RigCapabilities i Diagnostyki
                let probed = probe_of(app, &station_cfg.rigs[current_idx]);
                render_capabilities_and_diagnostics(ui, svc_snap.as_ref(), probed, lang);

                ui.add_space(4.0);

                // Krok 6: CAT Sharing (Hamlib Proxy Server)
                render_cat_sharing_section(app, ui, lang);

                ui.add_space(4.0);

                // Krok 7: Sterowanie rotorem (rotctld)
                render_rotor_section(app, ui, lang);
            });
        });
        render_footer(
            ui,
            app,
            &station_cfg,
            current_idx,
            &mut close_req,
            &mut cat_request,
        );
    });

    finish_cat_settings_frame(app, station_cfg, !is_open || close_req, cat_request);
}

/// Wynik testu, ale tylko tego radia i z tymi ustawieniami, które były testowane.
fn probe_of<'a>(app: &'a SpLogApp, rig: &RigConfig) -> Option<&'a ProbeOutcome> {
    let probed = app.cat.probed_rig.as_ref()?;
    (probed.id == rig.id && probed.backend == rig.backend)
        .then_some(app.cat.probe_result.as_ref())
        .flatten()
}

/// Pytanie przed usunięciem radia: `Some(true)` usuwa, `Some(false)` zostawia.
fn render_remove_question(
    ui: &mut egui::Ui,
    rig: &RigConfig,
    login: bool,
    lang: Language,
) -> Option<bool> {
    let name = if rig.display_name.is_empty() {
        rig.id.as_str()
    } else {
        &rig.display_name
    };
    let ask = if login {
        key::CAT_SETTINGS_REMOVE_ASK_LOGIN
    } else {
        key::CAT_SETTINGS_REMOVE_ASK
    };
    let text = Msg::new(ask).arg("name", name).text(lang);
    let shown = egui::RichText::new(format!("⚠ {text}")).color(ui.palette().warning);
    let shown = ui.add(egui::Label::new(shown).wrap());
    a11y::live_text(&shown, egui::accesskit::Live::Assertive, &text);
    let mut answer = None;
    ui.horizontal(|ui| {
        if ui.button(tr(key::CAT_SETTINGS_REMOVE_KEEP, lang)).clicked() {
            answer = Some(false);
        }
        let remove = egui::RichText::new(tr(key::CAT_SETTINGS_REMOVE_YES, lang));
        if ui.button(remove.color(ui.palette().danger)).clicked() {
            answer = Some(true);
        }
    });
    answer
}

/// Dlaczego tych ustawień nie można zapisać.
fn save_fault(app: &SpLogApp, station: &CatStationConfig, lang: Language) -> Option<String> {
    if let Err(e) = station.validate() {
        let why = tr(key::CAT_SETTINGS_VALIDATION_FAILED, lang);
        return Some(format!("{why}: {e}"));
    }
    let logins = &app.config.kenwood_lan_logins;
    let mut rigs = station.rigs.iter();
    let fault = rigs.find_map(|rig| kns_login_fault(rig, logins.get(&rig.id)))?;
    Some(fault.text(lang))
}

/// „Zapisz” i „Zamknij” pod przewijaną treścią. Powód odmowy stoi pod przyciskami, dopóki
/// operator go nie usunie.
fn render_footer(
    ui: &mut egui::Ui,
    app: &mut SpLogApp,
    station: &CatStationConfig,
    current_idx: usize,
    close: &mut bool,
    request: &mut CatServiceRequest,
) {
    let lang = app.gui.appearance.language;
    window_footer::show(ui, |ui| {
        let refused = ui.id().with("cat_save_refused");
        let fault = save_fault(app, station, lang);
        ui.horizontal(|ui| {
            let save = egui::RichText::new(tr(key::BTN_SAVE, lang)).strong();
            if ui.button(save).clicked() {
                ui.data_mut(|data| data.insert_temp(refused, fault.is_some()));
                if let Some(fault) = &fault {
                    app.cat.test_result = Some(fault.clone());
                } else {
                    // Synchronizacja legacy pól w app dla kompatybilności wstecznej
                    sync_legacy_fields_from_rig(app, &station.rigs[current_idx]);
                    if app.cat.connected || app.config.cat_auto_start_rigctld {
                        *request = CatServiceRequest::ApplySaved;
                    }
                    *close = true;
                }
            }
            if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                *close = true;
            }
        });
        if let Some(fault) = fault.filter(|_| ui.data(|data| data.get_temp(refused) == Some(true)))
        {
            let text = format!("⚠ {fault}");
            let shown = egui::RichText::new(&text).color(ui.palette().danger);
            let shown = ui.add(egui::Label::new(shown).wrap());
            a11y::live_text(&shown, egui::accesskit::Live::Assertive, &text);
        }
    });
}

/// Najdłuższe nadawanie z programu dla tego radia (watchdog TX). Nie ma wyłącznika.
fn render_tx_watchdog_setting(
    ui: &mut egui::Ui,
    secs: &mut u32,
    lang: crate::core::i18n::Language,
) {
    use crate::core::cat_config::{TX_WATCHDOG_MAX_SECS, TX_WATCHDOG_MIN_SECS};
    let label = tr(key::CAT_SETTINGS_TX_WATCHDOG, lang);
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        a11y::named(
            ui.add(
                egui::DragValue::new(secs)
                    .range(TX_WATCHDOG_MIN_SECS..=TX_WATCHDOG_MAX_SECS)
                    .suffix(" s"),
            ),
            label,
        );
    });
    ui.label(
        egui::RichText::new(tr(key::CAT_SETTINGS_TX_WATCHDOG_HINT, lang))
            .size(11.0)
            .color(ui.palette().text_muted),
    );
}

/// Co zrobić z usługą CAT po zakończeniu klatki okna CAT Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatServiceRequest {
    None,
    /// „Połącz z radiem”: edytowane radio jest już włączone (`prepare_rig_for_connect`).
    Connect,
    /// „Zapisz” przy aktywnym CAT: stan `enabled` radiów jest taki, jak ustawił operator.
    ApplySaved,
}

/// Przygotowuje edytowane radio do połączenia: „Połącz” to jawna intencja operatora, więc
/// wyłączone radio zostaje włączone, a pola legacy idą za nim.
fn prepare_rig_for_connect(app: &mut SpLogApp, rig: &mut RigConfig) {
    rig.enabled = true;
    sync_legacy_fields_from_rig(app, rig);
}

/// Kończy klatkę okna: najpierw przywraca edytowany `cat_station`, dopiero potem obsługuje
/// żądanie usługi CAT. „Zapisz” nie włącza radiów: z włączonym radiem CAT startuje ponownie,
/// a gdy operator wyłączył wszystkie, aktywny CAT jest zatrzymywany.
fn finish_cat_settings_frame(
    app: &mut SpLogApp,
    station_cfg: CatStationConfig,
    closing: bool,
    request: CatServiceRequest,
) {
    let any_enabled = station_cfg.rigs.iter().any(|rig| rig.enabled);
    if closing {
        if let Some(jh) = app.cat.probe_task.take() {
            jh.abort();
        }
        if app.cat.probe_running {
            app.cat.probe_running = false;
            app.cat.probe_state = crate::cat::probe::ProbeState::Cancelled;
        }
        app.gui.windows.show_cat_settings_window = false;
        app.config.cat_station = Some(station_cfg);
        end_cat_settings_edit(app);
        app.save_station_config();
    } else {
        app.config.cat_station = Some(station_cfg);
        app.gui.windows.show_cat_settings_window = true;
    }
    match request {
        CatServiceRequest::None => {}
        CatServiceRequest::Connect => app.start_cat_service(),
        CatServiceRequest::ApplySaved if any_enabled => app.apply_saved_cat(),
        CatServiceRequest::ApplySaved => {
            if app.cat.connected {
                app.stop_cat_service();
            }
        }
    }
}

/// Stan `Unknown` arbitra z przyczyną.
pub(crate) fn tx_unknown_text(
    reason: &crate::cat::tx_arbiter::TxUnknownReason,
    lang: crate::core::i18n::Language,
) -> String {
    let unknown = tr(key::CAT_SETTINGS_TX_UNKNOWN, lang);
    let reason = crate::gui::tx_status_window::reason_text(reason, lang);
    format!("⚠ {unknown} ({reason})")
}

/// Renderuje pasek stanu cyklu życia sesji ([`RigServiceState`]) oraz arbitrażu nadawania ([`TxArbiterState`]).
///
/// Zwraca `true`, gdy operator kliknął „Połącz z radiem”; usługę CAT uruchamia wywołujący po
/// przywróceniu `app.config.cat_station`.
#[must_use]
fn render_lifecycle_status_bar(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    rig: &RigConfig,
    svc_snap: Option<&crate::cat::service::RigServiceSnapshot>,
    cat_snap: &crate::cat::hub::RigHubSnapshot,
    lang: crate::core::i18n::Language,
) -> bool {
    let palette = ui.palette();
    let mut connect_req = false;
    ui.horizontal_wrapped(|ui| {
        // 1. Stan połączenia i usługi
        let (color, text) = if let Some(svc) = svc_snap {
            match svc.lifecycle {
                RigServiceState::Ready => {
                    (palette.success, tr(key::CAT_SETTINGS_STATE_CONNECTED, lang))
                }
                RigServiceState::Connecting => (
                    palette.warning,
                    tr(key::CAT_SETTINGS_STATE_CONNECTING, lang),
                ),
                RigServiceState::Degraded => {
                    (palette.warning, tr(key::CAT_SETTINGS_STATE_DEGRADED, lang))
                }
                RigServiceState::Disconnecting => (
                    palette.text_muted,
                    tr(key::CAT_SETTINGS_STATE_DISCONNECTING, lang),
                ),
                RigServiceState::Synchronizing => (
                    palette.accent,
                    tr(key::CAT_SETTINGS_STATE_SYNCHRONIZING, lang),
                ),
                RigServiceState::Created => (
                    palette.text_muted,
                    tr(key::CAT_SETTINGS_STATE_CREATED, lang),
                ),
                RigServiceState::Disconnected => (
                    palette.text_muted,
                    tr(key::CAT_SETTINGS_STATE_DISCONNECTED, lang),
                ),
                RigServiceState::Failed => {
                    (palette.danger, tr(key::CAT_SETTINGS_STATE_FAILED, lang))
                }
            }
        } else if app.cat.connected {
            (
                palette.warning,
                tr(key::CAT_SETTINGS_STATE_REGISTERING, lang),
            )
        } else {
            (palette.text_muted, "—")
        };

        ui.colored_label(color, format!("● {text}"));
        if let Some(problem) = svc_snap.and_then(|svc| svc.login_problem) {
            let text = format!("⚠ {}", problem.msg(&rig.display_name).text(lang));
            let shown = ui.colored_label(palette.danger, &text);
            a11y::live_text(&shown, egui::accesskit::Live::Polite, &text);
        }

        if app.cat.connected {
            if ui.button(tr(key::CAT_DISCONNECT_RADIO, lang)).clicked() {
                app.stop_cat_service();
            }
        } else if ui.button(tr(key::CAT_CONNECT_RADIO, lang)).clicked() {
            connect_req = true;
        }

        ui.separator();

        // 2. Prezentacja stanu arbitra TX
        ui.label(tr(key::CAT_SETTINGS_TX_ARBITER_STATUS, lang));
        match cat_snap.tx_state {
            TxArbiterState::Idle => {
                ui.colored_label(palette.success, tr(key::CAT_SETTINGS_TX_IDLE, lang));
            }
            TxArbiterState::Requesting { .. } => {
                ui.colored_label(palette.warning, tr(key::CAT_SETTINGS_TX_REQUESTING, lang));
            }
            TxArbiterState::Owned { ref rig_id, .. } => {
                let is_current = rig_id == &rig.id;
                let color = if is_current {
                    palette.tx
                } else {
                    palette.warning
                };
                ui.colored_label(
                    color,
                    format!("{}: {rig_id}", tr(key::CAT_SETTINGS_TX_OWNED, lang)),
                );
            }
            TxArbiterState::Releasing { .. } => {
                ui.colored_label(palette.warning, tr(key::CAT_SETTINGS_TX_RELEASING, lang));
            }
            TxArbiterState::Unknown { ref reason, .. } => {
                ui.colored_label(palette.danger, tx_unknown_text(reason, lang));
                if ui
                    .button(
                        egui::RichText::new(tr(key::CAT_SETTINGS_TX_RESYNC_BTN, lang))
                            .color(palette.warning)
                            .strong(),
                    )
                    .clicked()
                {
                    app.cat.tx_window.open();
                }
            }
        }
    });
    connect_req
}

/// Renderuje wybór rodzaju backendu CAT.
fn render_backend_kind_selector(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    rig: &mut RigConfig,
    lang: crate::core::i18n::Language,
) {
    let palette = ui.palette();
    ui.group(|ui| {
        ui.label(
            egui::RichText::new(tr(key::CAT_SETTINGS_STEP1_TITLE, lang))
                .strong()
                .color(palette.warning),
        );
        ui.add_space(2.0);

        ui.horizontal_wrapped(|ui| {
            let backends = [
                ("hamlib", tr(key::CAT_SETTINGS_BACKEND_HAMLIB, lang)),
                ("flrig", tr(key::CAT_SETTINGS_BACKEND_FLRIG, lang)),
                ("tci", tr(key::CAT_SETTINGS_BACKEND_TCI, lang)),
                ("icom", tr(key::CAT_SETTINGS_BACKEND_ICOM, lang)),
                ("kenwood", tr(key::CAT_SETTINGS_BACKEND_KENWOOD, lang)),
                ("yaesu", tr(key::CAT_SETTINGS_BACKEND_YAESU, lang)),
                ("elecraft", tr(key::CAT_SETTINGS_BACKEND_ELECRAFT, lang)),
                ("flexradio", tr(key::CAT_SETTINGS_BACKEND_FLEXRADIO, lang)),
            ];

            let current_kind = rig.backend.kind_str();

            for (tag, label) in backends {
                let is_sel = current_kind.eq_ignore_ascii_case(tag);
                if ui.selectable_label(is_sel, label).clicked() && !is_sel {
                    app.cat.form_cache.save(&rig.backend);
                    rig.backend = app.cat.form_cache.restore_or_default(tag);
                    app.config.cat_backend = tag.to_string();
                }
            }
        });
    });
}

/// Renderuje dynamiczny formularz w zależności od wybranego backendu.
fn render_backend_form(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    rig: &mut RigConfig,
    lang: crate::core::i18n::Language,
) {
    let palette = ui.palette();
    ui.group(|ui| {
        ui.label(
            egui::RichText::new(tr(key::CAT_SETTINGS_STEP2_TITLE, lang))
                .strong()
                .color(palette.warning),
        );
        ui.add_space(2.0);

        match &mut rig.backend {
            RigBackendConfig::Hamlib(cfg) => {
                render_hamlib_form(app, ui, &rig.id, cfg, lang);
            }
            RigBackendConfig::Flrig(cfg) => {
                render_flrig_form(ui, cfg, lang);
            }
            RigBackendConfig::Tci(cfg) => {
                render_tci_form(ui, cfg, lang);
            }
            RigBackendConfig::Icom(cfg) => {
                render_icom_form(ui, cfg, lang);
            }
            RigBackendConfig::Kenwood(cfg) => {
                let logins = &mut app.config.kenwood_lan_logins;
                let mut login = logins.get(&rig.id).cloned().unwrap_or_default();
                render_kenwood_form(ui, cfg, &mut login, lang);
                if login == KnsLogin::default() {
                    logins.remove(&rig.id);
                } else {
                    logins.insert(rig.id.clone(), login);
                }
            }
            RigBackendConfig::Yaesu(cfg) => {
                render_yaesu_form(ui, cfg, lang);
            }
            RigBackendConfig::Elecraft(cfg) => {
                render_elecraft_form(ui, cfg, lang);
            }
            RigBackendConfig::FlexRadio(cfg) => {
                render_flexradio_form(ui, cfg, lang);
            }
        }
    });
}

fn render_hamlib_form(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    rig_id: &RigId,
    cfg: &mut HamlibBackendConfig,
    lang: crate::core::i18n::Language,
) {
    // Każde radio ma swój typ połączenia; zanim operator go wybierze, mówią o nim ustawienia.
    let chosen = app.cat.hamlib.connections.get(rig_id).copied();
    let mut connection =
        chosen.unwrap_or(if cfg.auto_start_rigctld || !cfg.serial_port.is_empty() {
            CatConnection::Serial
        } else {
            CatConnection::Tcp
        });
    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_CONN_TYPE, lang));
        let is_serial = connection == CatConnection::Serial;
        if ui
            .selectable_label(is_serial, tr(key::CAT_SETTINGS_CONN_SERIAL, lang))
            .clicked()
        {
            connection = CatConnection::Serial;
            cfg.auto_start_rigctld = true;
        }
        if ui
            .selectable_label(!is_serial, tr(key::CAT_SETTINGS_CONN_TCP, lang))
            .clicked()
        {
            connection = CatConnection::Tcp;
            // Pod tym adresem działa `rigctld` operatora, więc program nie uruchamia swojego.
            cfg.auto_start_rigctld = false;
        }
    });
    let connections = &mut app.cat.hamlib.connections;
    connections.insert(rig_id.clone(), connection);

    ui.separator();

    if connection == CatConnection::Tcp {
        ui.horizontal(|ui| {
            let label = ui.label(net_label::host("TCP", lang));
            a11y::labelled(
                ui.add(egui::TextEdit::singleline(&mut cfg.host).desired_width(120.0)),
                &label,
            );
            ui.add_space(10.0);
            let label = ui.label(net_label::port("TCP", lang));
            port_field(ui, &label, &mut cfg.port);
        });
    } else {
        render_serial_port_selector(ui, &mut cfg.serial_port, &mut cfg.baud_rate, lang);

        ui.horizontal(|ui| {
            ui.checkbox(
                &mut cfg.auto_start_rigctld,
                tr(key::CAT_SETTINGS_AUTO_START_RIGCTLD, lang),
            )
            .on_hover_text(tr(key::CAT_SETTINGS_AUTO_START_RIGCTLD_TOOLTIP, lang));
        });

        if cfg.auto_start_rigctld {
            render_rigctld_supervisor_controls(app, ui, cfg, lang);
        }
    }

    // D-26: Hamlib od użytkownika — czy lokalny rigctld jest dostępny i skąd go wziąć.
    // Wskazówka niczego nie blokuje: host i port zdalnego demona można wpisać zawsze.
    render_hamlib_daemon_hint(app, ui, HamlibDaemon::Rigctld, lang);

    // Wyszukiwarka modelu radia dla Hamlib
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_SEARCH_MODEL, lang));
        a11y::named(
            ui.add(
                egui::TextEdit::singleline(&mut app.cat.model_search)
                    .hint_text("7300, FT-891, TS-590, G90, K4"),
            ),
            tr(key::CAT_SETTINGS_SEARCH_MODEL, lang),
        );
    });

    let current_rig_id = cfg
        .rig_model
        .parse::<u32>()
        .unwrap_or(app.config.cat_rig_id);
    let filtered_rigs = search_rig_models_by_mfg("", &app.cat.model_search);
    egui::ScrollArea::vertical()
        .max_height(80.0)
        .show(ui, |ui| {
            for m in filtered_rigs {
                let is_selected = current_rig_id == m.rig_id;
                let label_text = format!("[ID {:4}] {:15} - {:20}", m.rig_id, m.mfg, m.model);
                if ui.selectable_label(is_selected, label_text).clicked() {
                    cfg.rig_model = m.rig_id.to_string();
                    cfg.baud_rate = m.default_baud;
                }
            }
        });

    ui.horizontal(|ui| {
        let palette = ui.palette();
        ui.label(egui::RichText::new(format!("{}:", tr(key::CAT_RIG_MODEL, lang))).strong());
        let name = hamlib_model_name(&current_rig_id.to_string())
            .or_else(|| Some(cfg.rig_model.clone()).filter(|name| !name.is_empty()))
            .unwrap_or_else(|| "—".to_string());
        ui.colored_label(palette.accent, format!("{name} (ID: {current_rig_id})"));
    });
}

fn render_flrig_form(
    ui: &mut egui::Ui,
    cfg: &mut FlrigBackendConfig,
    lang: crate::core::i18n::Language,
) {
    let palette = ui.palette();
    ui.horizontal(|ui| {
        let label = ui.label(net_label::host("FLRig XML-RPC", lang));
        a11y::labelled(
            ui.add(egui::TextEdit::singleline(&mut cfg.host).desired_width(120.0)),
            &label,
        );
        ui.add_space(10.0);
        let label = ui.label(net_label::port("FLRig XML-RPC", lang));
        port_field(ui, &label, &mut cfg.port);
        ui.label(
            egui::RichText::new(
                Msg::new(key::CAT_SETTINGS_DEFAULT_PORT)
                    .arg("port", 12345)
                    .text(lang),
            )
            .size(11.0)
            .color(palette.text_muted),
        );
    });
}

fn render_tci_form(
    ui: &mut egui::Ui,
    cfg: &mut TciBackendConfig,
    lang: crate::core::i18n::Language,
) {
    let palette = ui.palette();
    ui.horizontal(|ui| {
        let label = ui.label(net_label::host("TCI WebSocket", lang));
        a11y::labelled(
            ui.add(egui::TextEdit::singleline(&mut cfg.host).desired_width(120.0)),
            &label,
        );
        ui.add_space(10.0);
        let label = ui.label(net_label::port("TCI WebSocket", lang));
        port_field(ui, &label, &mut cfg.port);
        ui.label(
            egui::RichText::new(
                Msg::new(key::CAT_SETTINGS_DEFAULT_PORT)
                    .arg("port", 40001)
                    .text(lang),
            )
            .size(11.0)
            .color(palette.text_muted),
        );
    });
}

fn render_native_model_selector(
    ui: &mut egui::Ui,
    lang: crate::core::i18n::Language,
    id_salt: &str,
    vendor: crate::cat::native::profile::RigVendor,
    model: &mut String,
) -> Option<&'static crate::cat::native::profile::RigModelProfile> {
    let profiles = crate::cat::native::registry::profiles_by_vendor(vendor);
    let mut picked = None;
    let selected_label = if model.trim().is_empty() {
        "—".to_string()
    } else {
        model.clone()
    };
    a11y::named(
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(selected_label)
            .width(130.0)
            .show_ui(ui, |ui| {
                for profile in profiles {
                    let is_selected = model.eq_ignore_ascii_case(profile.model_id);
                    if ui
                        .selectable_label(is_selected, profile.model_id)
                        .on_hover_text(profile.name)
                        .clicked()
                    {
                        *model = profile.model_id.to_string();
                        picked = Some(profile);
                    }
                }
            })
            .response,
        tr(key::CAT_SETTINGS_MODEL, lang),
    );
    picked
}

fn render_icom_form(
    ui: &mut egui::Ui,
    cfg: &mut IcomBackendConfig,
    lang: crate::core::i18n::Language,
) {
    render_serial_port_selector(ui, &mut cfg.port_name, &mut cfg.baud_rate, lang);

    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_CIV_ADDRESS, lang));
        let civ_edit_id = ui.make_persistent_id("icom_civ_address_input");
        let is_focused = ui.ctx().memory(|m| m.has_focus(civ_edit_id));
        let mut civ_str = if is_focused {
            ui.ctx()
                .data_mut(|d| d.get_temp::<String>(civ_edit_id))
                .unwrap_or_else(|| format!("0x{:02X}", cfg.civ_address))
        } else {
            format!("0x{:02X}", cfg.civ_address)
        };
        let resp = a11y::named(
            ui.add(
                egui::TextEdit::singleline(&mut civ_str)
                    .id(civ_edit_id)
                    .desired_width(64.0),
            ),
            tr(key::CAT_SETTINGS_CIV_ADDRESS, lang),
        );
        if resp.changed() {
            let clean = civ_str
                .trim()
                .trim_start_matches("0x")
                .trim_start_matches("0X");
            if let Ok(val) = u8::from_str_radix(clean, 16)
                && (0x01..=0xFE).contains(&val)
            {
                cfg.civ_address = val;
                cfg.civ_address_explicit = true;
            }
        }
        if resp.has_focus() {
            ui.ctx().data_mut(|d| d.insert_temp(civ_edit_id, civ_str));
        } else if resp.lost_focus() {
            ui.ctx().data_mut(|d| d.remove::<String>(civ_edit_id));
        }

        ui.add_space(10.0);
        ui.label(
            Msg::new(key::CAT_SETTINGS_MODEL_OF)
                .arg("brand", "Icom")
                .text(lang),
        );
        if let Some(profile) = render_native_model_selector(
            ui,
            lang,
            "cat_icom_model_combo",
            crate::cat::native::profile::RigVendor::Icom,
            &mut cfg.model,
        ) && let Some(default_addr) = profile.default_ci_v_address
        {
            cfg.civ_address = default_addr;
            cfg.civ_address_explicit = false;
            ui.ctx().data_mut(|d| d.remove::<String>(civ_edit_id));
        }
        a11y::named(
            ui.add(egui::TextEdit::singleline(&mut cfg.model).desired_width(110.0)),
            tr(key::CAT_SETTINGS_MODEL, lang),
        );
    });
}

/// Czego brakuje kontu sieciowemu tego radia (`None`: konto jest puste albo poprawne).
fn kns_login_fault(rig: &RigConfig, login: Option<&KnsLogin>) -> Option<Msg> {
    let RigBackendConfig::Kenwood(cfg) = &rig.backend else {
        return None;
    };
    let login = login.filter(|login| !login.account.is_empty())?;
    if matches!(cfg.transport, KenwoodTransportConfig::Serial { .. }) {
        return None;
    }
    let fault = if !kns_login_text_fits(&cfg.model, &login.account) {
        key::CAT_KNS_BAD_ACCOUNT
    } else if login.password.is_empty() {
        key::CAT_KNS_NO_PASSWORD
    } else if !kns_login_text_fits(&cfg.model, &login.password) {
        key::CAT_KNS_BAD_PASSWORD
    } else {
        return None;
    };
    Some(Msg::new(fault).arg("limit", kns_login_limit(&cfg.model)))
}

/// Konto i hasło sieciowe radia Kenwood.
fn render_kns_login(ui: &mut egui::Ui, login: &mut KnsLogin, model: &str, lang: Language) {
    let account = tr(key::CAT_KNS_ACCOUNT, lang);
    let password = tr(key::CAT_KNS_PASSWORD, lang);
    ui.horizontal(|ui| {
        ui.label(format!("{account}:"));
        a11y::named(
            ui.add(egui::TextEdit::singleline(&mut login.account).desired_width(140.0)),
            account,
        );
        ui.add_space(10.0);
        ui.label(format!("{password}:"));
        secret_field(ui, password, &mut login.password, 140.0, lang);
    });
    let hint = Msg::new(key::CAT_KNS_HINT)
        .arg("limit", kns_login_limit(model))
        .text(lang);
    let muted = ui.palette().text_muted;
    ui.label(egui::RichText::new(hint).size(11.0).color(muted));
}

fn render_kenwood_form(
    ui: &mut egui::Ui,
    cfg: &mut KenwoodBackendConfig,
    login: &mut KnsLogin,
    lang: crate::core::i18n::Language,
) {
    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_TRANSPORT_TYPE, lang));
        let is_serial = matches!(cfg.transport, KenwoodTransportConfig::Serial { .. });
        if ui
            .selectable_label(is_serial, tr(key::CAT_SETTINGS_TRANSPORT_SERIAL, lang))
            .clicked()
            && !is_serial
        {
            cfg.transport = KenwoodTransportConfig::Serial {
                port_name: "COM1".to_string(),
                baud_rate: 115_200,
            };
        }
        if ui
            .selectable_label(!is_serial, tr(key::CAT_SETTINGS_TRANSPORT_LAN, lang))
            .clicked()
            && is_serial
        {
            cfg.transport = KenwoodTransportConfig::Lan {
                host: "127.0.0.1".to_string(),
                port: 60000,
            };
        }
    });

    match cfg.transport {
        KenwoodTransportConfig::Serial {
            ref mut port_name,
            ref mut baud_rate,
        } => {
            render_serial_port_selector(ui, port_name, baud_rate, lang);
        }
        KenwoodTransportConfig::Lan {
            ref mut host,
            ref mut port,
        } => {
            ui.horizontal(|ui| {
                let label = ui.label(net_label::host("KNS", lang));
                a11y::labelled(
                    ui.add(egui::TextEdit::singleline(host).desired_width(120.0)),
                    &label,
                );
                ui.add_space(10.0);
                let label = ui.label(net_label::port("KNS", lang));
                port_field(ui, &label, port);
            });
            render_kns_login(ui, login, &cfg.model, lang);
        }
    }

    ui.horizontal(|ui| {
        ui.label(
            Msg::new(key::CAT_SETTINGS_MODEL_OF)
                .arg("brand", "Kenwood")
                .text(lang),
        );
        render_native_model_selector(
            ui,
            lang,
            "cat_kenwood_model_combo",
            crate::cat::native::profile::RigVendor::Kenwood,
            &mut cfg.model,
        );
        a11y::named(
            ui.add(egui::TextEdit::singleline(&mut cfg.model).desired_width(120.0)),
            tr(key::CAT_SETTINGS_MODEL, lang),
        );
    });
}

fn render_yaesu_form(
    ui: &mut egui::Ui,
    cfg: &mut YaesuBackendConfig,
    lang: crate::core::i18n::Language,
) {
    render_serial_port_selector(ui, &mut cfg.port_name, &mut cfg.baud_rate, lang);

    ui.horizontal(|ui| {
        ui.label(
            Msg::new(key::CAT_SETTINGS_MODEL_OF)
                .arg("brand", "Yaesu")
                .text(lang),
        );
        render_native_model_selector(
            ui,
            lang,
            "cat_yaesu_model_combo",
            crate::cat::native::profile::RigVendor::Yaesu,
            &mut cfg.model,
        );
        a11y::named(
            ui.add(egui::TextEdit::singleline(&mut cfg.model).desired_width(120.0)),
            tr(key::CAT_SETTINGS_MODEL, lang),
        );
    });
}

fn render_elecraft_form(
    ui: &mut egui::Ui,
    cfg: &mut ElecraftBackendConfig,
    lang: crate::core::i18n::Language,
) {
    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_TRANSPORT_TYPE, lang));
        let is_serial = matches!(cfg.transport, ElecraftTransportConfig::Serial { .. });
        if ui
            .selectable_label(is_serial, tr(key::CAT_SETTINGS_TRANSPORT_SERIAL, lang))
            .clicked()
            && !is_serial
        {
            cfg.transport = ElecraftTransportConfig::Serial {
                port_name: "COM1".to_string(),
                baud_rate: 38400,
            };
        }
        if ui
            .selectable_label(!is_serial, tr(key::CAT_SETTINGS_TRANSPORT_LAN, lang))
            .clicked()
            && is_serial
        {
            cfg.transport = ElecraftTransportConfig::Tcp {
                host: "127.0.0.1".to_string(),
                port: 9200,
            };
        }
    });

    match cfg.transport {
        ElecraftTransportConfig::Serial {
            ref mut port_name,
            ref mut baud_rate,
        } => {
            render_serial_port_selector(ui, port_name, baud_rate, lang);
        }
        ElecraftTransportConfig::Tcp {
            ref mut host,
            ref mut port,
        } => {
            ui.horizontal(|ui| {
                let label = ui.label(net_label::host("K4 TCP", lang));
                a11y::labelled(
                    ui.add(egui::TextEdit::singleline(host).desired_width(120.0)),
                    &label,
                );
                ui.add_space(10.0);
                let label = ui.label(net_label::port("K4 TCP", lang));
                port_field(ui, &label, port);
            });
        }
    }

    ui.horizontal(|ui| {
        ui.label(
            Msg::new(key::CAT_SETTINGS_MODEL_OF)
                .arg("brand", "Elecraft")
                .text(lang),
        );
        render_native_model_selector(
            ui,
            lang,
            "cat_elecraft_model_combo",
            crate::cat::native::profile::RigVendor::Elecraft,
            &mut cfg.model,
        );
        a11y::named(
            ui.add(egui::TextEdit::singleline(&mut cfg.model).desired_width(120.0)),
            tr(key::CAT_SETTINGS_MODEL, lang),
        );
    });
}

fn render_flexradio_form(
    ui: &mut egui::Ui,
    cfg: &mut FlexRadioBackendConfig,
    lang: crate::core::i18n::Language,
) {
    ui.horizontal(|ui| {
        ui.label(format!("{}:", tr(key::CAT_SETTINGS_CONN_TYPE, lang)));
        let is_auto = matches!(cfg.connection, FlexRadioConnectionConfig::AutoDiscovery);
        if ui
            .selectable_label(is_auto, tr(key::CAT_SETTINGS_FLEX_DISCOVERY, lang))
            .clicked()
            && !is_auto
        {
            cfg.connection = FlexRadioConnectionConfig::AutoDiscovery;
        }
        if ui
            .selectable_label(!is_auto, tr(key::CAT_SETTINGS_FLEX_DIRECT, lang))
            .clicked()
            && is_auto
        {
            cfg.connection = FlexRadioConnectionConfig::Manual {
                host: "127.0.0.1".to_string(),
                port: 4992,
            };
        }
    });

    if let FlexRadioConnectionConfig::Manual {
        ref mut host,
        ref mut port,
    } = cfg.connection
    {
        ui.horizontal(|ui| {
            let label = ui.label(net_label::host("FlexRadio", lang));
            a11y::labelled(
                ui.add(egui::TextEdit::singleline(host).desired_width(120.0)),
                &label,
            );
            ui.add_space(10.0);
            let label = ui.label(net_label::port("FlexRadio", lang));
            port_field(ui, &label, port);
        });
    }

    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_FLEX_SLICE, lang));
        let mut slice_val = cfg.slice_id.unwrap_or(0);
        if a11y::named(
            ui.add(egui::DragValue::new(&mut slice_val).range(0..=7)),
            tr(key::CAT_SETTINGS_FLEX_SLICE, lang),
        )
        .changed()
        {
            cfg.slice_id = Some(slice_val);
        }
        ui.add_space(10.0);
        ui.label(tr(key::CAT_SETTINGS_MODEL, lang));
        let mut model_str = cfg.model.clone().unwrap_or_default();
        let combo_picked = render_native_model_selector(
            ui,
            lang,
            "cat_flexradio_model_combo",
            crate::cat::native::profile::RigVendor::FlexRadio,
            &mut model_str,
        )
        .is_some();
        let text_changed = a11y::named(
            ui.add(egui::TextEdit::singleline(&mut model_str).desired_width(100.0)),
            tr(key::CAT_SETTINGS_MODEL, lang),
        )
        .changed();
        if combo_picked || text_changed {
            cfg.model = if model_str.trim().is_empty() {
                None
            } else {
                Some(model_str.trim().to_string())
            };
        }
    });
}

fn render_serial_port_selector(
    ui: &mut egui::Ui,
    port_name: &mut String,
    baud_rate: &mut u32,
    lang: crate::core::i18n::Language,
) {
    ui.horizontal(|ui| {
        ui.label(tr(key::CAT_SETTINGS_SERIAL_PORT_LABEL, lang));
        a11y::named(
            ui.add(
                egui::TextEdit::singleline(port_name)
                    .desired_width(95.0)
                    .hint_text("COM3, /dev/ttyUSB0"),
            ),
            tr(key::CAT_SETTINGS_SERIAL_PORT_LABEL, lang),
        );
        let port_presets: &[&str] = if cfg!(target_os = "windows") {
            &[
                "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "COM10",
                "COM11", "COM12",
            ]
        } else {
            &[
                "/dev/ttyUSB0",
                "/dev/ttyUSB1",
                "/dev/ttyACM0",
                "/dev/ttyACM1",
                "/dev/ttyS0",
            ]
        };
        a11y::named(
            egui::ComboBox::from_id_salt("cat_serial_port_preset_combo")
                .width(85.0)
                .selected_text(if port_name.is_empty() {
                    "—"
                } else {
                    port_name.as_str()
                })
                .show_ui(ui, |ui| {
                    for &p in port_presets {
                        ui.selectable_value(port_name, p.to_string(), p);
                    }
                })
                .response,
            tr(key::A11Y_SERIAL_PORT_PRESETS, lang),
        );

        ui.add_space(6.0);
        ui.label(tr(key::CAT_SETTINGS_BAUD_RATE_LABEL, lang));
        a11y::named(
            egui::ComboBox::from_id_salt("cat_baud_combo")
                .selected_text(format!("{baud_rate} bps"))
                .show_ui(ui, |ui| {
                    for &b in &[4800, 9600, 19200, 38400, 57600, 115_200] {
                        ui.selectable_value(baud_rate, b, format!("{b} bps"));
                    }
                })
                .response,
            tr(key::CAT_SETTINGS_BAUD_RATE_LABEL, lang),
        );
    });
}

/// Etykieta wartości `hamlib_source = "bundled"` (zapis konfiguracji bez zmian).
///
/// Windows: Portable ZIP zawiera `hamlib/bin/rigctld.exe` — „📦 Wbudowany”. Inne systemy
/// (D-26): paczki nie zawierają Hamlib, a ta wartość oznacza „katalog programu, potem PATH”
/// (`RigctldSupervisor::find_rigctld_binary`), więc etykieta „Wbudowany” byłaby myląca.
pub(crate) const fn hamlib_bundled_source_label(windows: bool) -> crate::core::i18n::Key {
    if windows {
        key::CAT_SETTINGS_HAMLIB_SOURCE_BUNDLED
    } else {
        key::CAT_SETTINGS_HAMLIB_SOURCE_PROGRAM_DIR
    }
}

fn render_rigctld_supervisor_controls(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    cfg: &mut HamlibBackendConfig,
    lang: crate::core::i18n::Language,
) {
    if cfg.hamlib_source.is_empty() && !app.config.cat_hamlib_source.is_empty() {
        cfg.hamlib_source.clone_from(&app.config.cat_hamlib_source);
    }
    if cfg.custom_rigctld_path.is_empty() && !app.config.cat_custom_rigctld_path.is_empty() {
        cfg.custom_rigctld_path
            .clone_from(&app.config.cat_custom_rigctld_path);
    }
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{}:", tr(key::CAT_SETTINGS_HAMLIB_SOURCE, lang))).strong(),
        );
        ui.selectable_value(
            &mut cfg.hamlib_source,
            "bundled".to_string(),
            tr(
                hamlib_bundled_source_label(cfg!(target_os = "windows")),
                lang,
            ),
        );
        ui.selectable_value(
            &mut cfg.hamlib_source,
            "system".to_string(),
            tr(key::CAT_SETTINGS_HAMLIB_SOURCE_SYSTEM, lang),
        );
    });
    app.config.cat_hamlib_source.clone_from(&cfg.hamlib_source);

    // Wykryty plik rigctld pokazuje wskazówka D-26 pod formularzem (wykrywanie w tle).
    let palette = ui.palette();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(key::CAT_SETTINGS_CUSTOM_PATH_LABEL, lang)).size(11.0));
        a11y::named(
            ui.add(
                egui::TextEdit::singleline(&mut cfg.custom_rigctld_path)
                    .desired_width(220.0)
                    .hint_text(tr(key::CAT_SETTINGS_CUSTOM_PATH_HINT, lang)),
            ),
            tr(key::CAT_SETTINGS_CUSTOM_PATH_LABEL, lang),
        );
    });
    app.config
        .cat_custom_rigctld_path
        .clone_from(&cfg.custom_rigctld_path);

    if let Some(ref mut sup) = app.cat.hamlib.rigctld_supervisor
        && sup.is_running()
        && let Some(pid) = sup.pid()
    {
        ui.horizontal(|ui| {
            ui.colored_label(palette.success, "●");
            ui.label(
                egui::RichText::new(format!(
                    "{} (PID: {pid})",
                    tr(key::CAT_SETTINGS_RUNNING_PID, lang)
                ))
                .size(11.0)
                .color(palette.success),
            );
        });
    }
}

/// Renderuje asynchroniczny, strictly read-only probe runner.
fn render_probe_section(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    rig: &RigConfig,
    lang: crate::core::i18n::Language,
) {
    ui.group(|ui| {
        ui.horizontal(|ui| {
            let btn = ui.add_enabled(
                !app.cat.probe_running,
                egui::Button::new(tr(key::CAT_SETTINGS_PROBE_BTN, lang)),
            );
            let login = app.config.kenwood_lan_logins.get(&rig.id).cloned();
            if let Some(fault) = kns_login_fault(rig, login.as_ref()) {
                let text = egui::RichText::new(format!("⚠ {}", fault.text(lang)));
                ui.label(text.color(ui.palette().danger));
            }
            if btn.clicked() {
                if let Err(e) = rig.validate() {
                    app.cat.test_result = Some(format!(
                        "{}: {e}",
                        tr(key::CAT_SETTINGS_VALIDATION_FAILED, lang)
                    ));
                    app.cat.probe_state = crate::cat::probe::ProbeState::Failed {
                        generation: app.cat.probe_generation,
                        error: e.to_string(),
                    };
                } else {
                    app.cat.probe_generation += 1;
                    let current_gen = app.cat.probe_generation;
                    app.cat.probe_state = crate::cat::probe::ProbeState::Running {
                        generation: current_gen,
                    };
                    let (tx, rx) = std::sync::mpsc::channel();
                    app.cat.probe_rx = Some(rx);
                    app.cat.probe_running = true;
                    app.cat.probe_result = None;
                    let rig_copy = rig.clone();
                    app.cat.probed_rig = Some(rig.clone());

                    let handle = tokio::spawn(async move {
                        let res = RigProbeRunner::probe_with_login(&rig_copy, login.as_ref()).await;
                        let _ = tx.send((current_gen, res));
                    });
                    app.cat.probe_task = Some(handle);
                }
            }

            // Diagnostyka CAT (D-17/D-18): niemodalne okno — test połączenia działa dalej.
            if ui.button(tr(key::CAT_DIAG_OPEN, lang)).clicked() {
                app.gui.dialogs.cat_diagnostics.is_open = true;
            }

            let palette = ui.palette();
            let probed = app.cat.probed_rig.as_ref();
            if app.cat.probe_running && probed.is_some_and(|probed| probed.id == rig.id) {
                ui.spinner();
                ui.colored_label(palette.warning, tr(key::CAT_SETTINGS_PROBE_RUNNING, lang));
            }
        });

        let palette = ui.palette();
        if let Some(probe_res) = probe_of(app, rig) {
            ui.add_space(2.0);
            match probe_res {
                Ok(res) => {
                    ui.colored_label(
                        palette.success,
                        format!("✔ {}", tr(key::CAT_SETTINGS_PROBE_SUCCESS, lang)),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{}: {}",
                            tr(key::CAT_SETTINGS_PROBE_IDENTITY, lang),
                            res.identity.as_deref().unwrap_or("—")
                        ));
                        ui.label("|");
                        ui.label(format!(
                            "{}: {}",
                            tr(key::CAT_SETTINGS_MODEL, lang),
                            res.model.as_deref().unwrap_or("—")
                        ));
                        ui.label("|");
                        ui.label(format!(
                            "{}: {}",
                            tr(key::CAT_SETTINGS_PROBE_FIRMWARE, lang),
                            res.firmware.as_deref().unwrap_or("—")
                        ));
                        if !res.safe_diagnostic.is_empty() {
                            ui.label("|");
                            ui.label(format!(
                                "{}: {}",
                                tr(key::CAT_SETTINGS_PROBE_INFO, lang),
                                res.safe_diagnostic
                            ));
                        }
                    });
                }
                Err(e) => {
                    let why = match e {
                        RigError::Login { .. } => e.msg().text(lang),
                        _ => e.to_string(),
                    };
                    ui.colored_label(
                        palette.danger,
                        format!(
                            "✖ {}: {}",
                            tr(key::CAT_SETTINGS_PROBE_FAILED, lang),
                            redact_sensitive_info(&why)
                        ),
                    );
                }
            }
        }

        if let Some(ref res) = app.cat.test_result {
            ui.add_space(2.0);
            ui.colored_label(palette.accent, res);
        }
    });
}

/// Renderuje zestaw odznak możliwości technicznych oraz bezpieczną diagnostykę sesji.
fn render_capabilities_and_diagnostics(
    ui: &mut egui::Ui,
    svc_snap: Option<&crate::cat::service::RigServiceSnapshot>,
    probe_res: Option<&ProbeOutcome>,
    lang: crate::core::i18n::Language,
) {
    let caps = svc_snap.map(|s| s.capabilities).or_else(|| {
        probe_res
            .and_then(|r| r.as_ref().ok())
            .map(|p| p.capabilities)
    });

    let palette = ui.palette();
    ui.group(|ui| {
        ui.label(
            egui::RichText::new(tr(key::CAT_SETTINGS_CAPABILITIES_TITLE, lang))
                .strong()
                .color(palette.accent),
        );

        if let Some(caps) = caps {
            ui.horizontal_wrapped(|ui| {
                for (name, present) in [
                    (key::CAT_SETTINGS_CAP_VFO, caps.frequency),
                    (key::CAT_SETTINGS_CAP_MODE, caps.mode),
                    (key::CAT_SETTINGS_CAP_PASSBAND, caps.passband),
                    (key::CAT_SETTINGS_CAP_SPLIT, caps.split),
                    (key::CAT_SETTINGS_CAP_PTT, caps.ptt),
                    (key::CAT_SETTINGS_CAP_RIT, caps.rit || caps.xit),
                    (key::CAT_SETTINGS_CAP_POWER, caps.power),
                    (key::CAT_SETTINGS_CAP_SMETER, caps.s_meter),
                ] {
                    render_cap_badge(ui, tr(name, lang), present, lang);
                }
            });
        } else {
            let unknown = tr(key::CAT_SETTINGS_CAPS_UNKNOWN, lang);
            ui.label(egui::RichText::new(unknown).color(palette.text_muted));
        }

        if let Some(svc) = svc_snap {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(tr(key::CAT_SETTINGS_DIAGNOSTICS_TITLE, lang))
                    .size(11.0)
                    .color(palette.text_muted),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{}: {}",
                    tr(key::CAT_SETTINGS_STATE_GENERATION, lang),
                    svc.state_generation
                ));
                ui.label("|");
                ui.label(format!(
                    "{}: {:?}",
                    tr(key::CAT_SETTINGS_FRESHNESS, lang),
                    svc.freshness
                ));
                if let Some(ref err) = svc.last_error {
                    ui.label("|");
                    ui.colored_label(
                        palette.danger,
                        format!(
                            "{}: {}",
                            tr(key::CAT_SETTINGS_LAST_ERROR, lang),
                            redact_sensitive_info(err)
                        ),
                    );
                }
            });
        }
    });
}

/// Jedna możliwość radia ze słowem „jest” albo „brak”: kolor ramki tylko pomaga.
fn render_cap_badge(ui: &mut egui::Ui, name: &str, present: bool, lang: Language) {
    let palette = ui.palette();
    let (word, border) = if present {
        (key::CAT_SETTINGS_CAP_PRESENT, palette.success)
    } else {
        (key::CAT_SETTINGS_CAP_ABSENT, palette.border)
    };
    let text = format!("{name}: {}", tr(word, lang));
    // Ramka sama nie przechodzi do nowego wiersza.
    crate::gui::text_room::wrap_before(ui, &text, 0.0);
    let text = egui::RichText::new(text).color(palette.text_primary);
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(egui::Stroke::new(1.0, border))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            let label = egui::Label::new(text.size(12.0));
            ui.add(label.wrap_mode(egui::TextWrapMode::Extend));
        });
}

fn render_cat_sharing_section(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: crate::core::i18n::Language,
) {
    let palette = ui.palette();
    ui.group(|ui| {
        ui.label(
            egui::RichText::new(tr(key::CAT_SETTINGS_SHARING_TITLE, lang))
                .strong()
                .color(palette.accent),
        );
        ui.horizontal(|ui| {
            if ui
                .checkbox(
                    &mut app.config.cat_sharing_enabled,
                    tr(key::CAT_SETTINGS_SHARING_ENABLE, lang),
                )
                .changed()
            {
                app.toggle_cat_proxy_server();
                app.save_station_config();
            }
            ui.add_space(10.0);
            ui.label(tr(key::CAT_SETTINGS_SERVER_PORT, lang));
            let port = a11y::named(
                ui.add(egui::DragValue::new(&mut app.config.cat_sharing_port).range(1024..=65535)),
                tr(key::CAT_SETTINGS_SERVER_PORT, lang),
            );
            // Nowy port obowiązuje od razu: działające proxy jest uruchamiane ponownie
            // (po zakończeniu przeciągania, nie przy każdym kroku).
            let port_committed = port.drag_stopped() || (port.changed() && !port.dragged());
            if port_committed {
                if app.config.cat_sharing_enabled {
                    app.toggle_cat_proxy_server();
                }
                app.save_station_config();
            }
        });

        if app.cat.sharing_active {
            ui.label(
                egui::RichText::new(format!("● 127.0.0.1:{}", app.config.cat_sharing_port))
                    .color(palette.success)
                    .size(11.0),
            );
        }
    });
}

/// D-26: dostępność lokalnego demona Hamlib i wskazówka instalacji. Wykrywanie (`PATH`,
/// katalogi instalacyjne, Flatpak) biegnie w tle w [`crate::cat::hamlib_tools::DaemonProbe`];
/// w klatce jest tylko odczyt zapamiętanego wyniku. Wskazówka nie blokuje wpisania hosta
/// i portu zdalnego albo już uruchomionego demona.
fn render_hamlib_daemon_hint(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    daemon: HamlibDaemon,
    lang: crate::core::i18n::Language,
) {
    let lookup_key = DaemonLookupKey::new(
        &app.config.cat_hamlib_source,
        &app.config.cat_custom_rigctld_path,
    );
    let repaint = ui.ctx().clone();
    let hint = app
        .cat
        .hamlib
        .daemons
        .poll(&lookup_key, move || repaint.request_repaint())
        .map(|lookup| hamlib_tools::hint(daemon, lookup, cfg!(target_os = "linux")));
    let palette = ui.palette();
    let name = daemon.name();
    ui.horizontal_wrapped(|ui| {
        match hint {
            None => {
                ui.label(
                    egui::RichText::new(
                        Msg::new(key::CAT_SETTINGS_HAMLIB_CHECKING)
                            .arg("daemon", name)
                            .text(lang),
                    )
                    .size(11.0)
                    .color(palette.text_muted),
                );
            }
            Some(DaemonHint::Found(path)) => {
                ui.colored_label(palette.success, "✔");
                ui.label(
                    egui::RichText::new(format!(
                        "{} ({name}): {}",
                        tr(key::CAT_SETTINGS_DETECTED_BINARY, lang),
                        path.display()
                    ))
                    .size(11.0)
                    .color(palette.text_muted),
                );
            }
            Some(DaemonHint::FlatpakHost { port }) => {
                ui.colored_label(palette.info, "🔗");
                ui.label(
                    egui::RichText::new(
                        Msg::new(key::CAT_SETTINGS_HAMLIB_FLATPAK_HINT)
                            .arg("daemon", name)
                            .arg("port", port)
                            .text(lang),
                    )
                    .size(11.0),
                );
            }
            Some(DaemonHint::Install { linux }) => {
                if daemon == HamlibDaemon::Rigctld {
                    ui.label(
                        egui::RichText::new(tr(key::CAT_SETTINGS_BINARY_NOT_FOUND, lang))
                            .size(11.0)
                            .color(palette.warning),
                    );
                } else {
                    ui.colored_label(palette.warning, "⚠");
                }
                let message = if linux {
                    key::CAT_SETTINGS_HAMLIB_INSTALL_LINUX
                } else {
                    key::CAT_SETTINGS_HAMLIB_INSTALL_OTHER
                };
                ui.label(
                    egui::RichText::new(Msg::new(message).arg("daemon", name).text(lang))
                        .size(11.0),
                );
            }
        }
        if ui
            .small_button(tr(key::CAT_SETTINGS_HAMLIB_RECHECK, lang))
            .clicked()
        {
            app.cat.hamlib.daemons.refresh();
        }
    });
}

fn render_rotor_section(app: &mut SpLogApp, ui: &mut egui::Ui, lang: crate::core::i18n::Language) {
    let palette = ui.palette();
    ui.group(|ui| {
        ui.label(
            egui::RichText::new(tr(key::CAT_SETTINGS_ROTOR_SECTION, lang))
                .strong()
                .color(palette.accent),
        );
        ui.horizontal(|ui| {
            let label = ui.label(net_label::host("rotctld", lang));
            a11y::labelled(
                ui.add(egui::TextEdit::singleline(&mut app.config.rotor_host).desired_width(110.0)),
                &label,
            );
            ui.add_space(10.0);
            let label = ui.label(net_label::port("rotctld", lang));
            port_field(ui, &label, &mut app.config.rotor_port);
        });
        // D-26: rotctld od użytkownika (dystrybucja albo zdalny demon po TCP).
        render_hamlib_daemon_hint(app, ui, HamlibDaemon::Rotctld, lang);
    });
}

#[cfg(test)]
#[path = "cat_settings_kns_tests.rs"]
mod kns_tests;

/// Aplikacja GUI do testów jednostkowych (baza w pamięci, bez konfiguracji użytkownika).
#[cfg(test)]
pub(crate) fn gui_test_app() -> SpLogApp {
    use crate::gui::app::{AppDeps, AppInit, ShutdownPolicy};
    use std::sync::{Arc, Mutex};
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let init = AppInit {
        config: crate::core::station::AppConfig::default(),
        config_file_path: std::env::temp_dir().join(format!(
            "splogbook-gui-unit-test-{}-{n}.json",
            std::process::id()
        )),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(
            crate::core::database::LogDatabase::open_in_memory().expect("in-memory database"),
        )),
        prefix_matcher: Arc::new(crate::core::prefix::PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(crate::core::scp::ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app
}

fn sync_legacy_fields_from_rig(app: &mut SpLogApp, rig: &RigConfig) {
    app.config.cat_poll_rate_ms = rig.poll_interval_ms;
    app.config.cat_backend = rig.backend.kind_str().to_string();
    // Auto-start rigctld dotyczy wyłącznie radia Hamlib; inny backend nie może
    // odziedziczyć ustawienia po poprzednim radiu.
    app.config.cat_auto_start_rigctld = false;

    match &rig.backend {
        RigBackendConfig::Hamlib(cfg) => {
            app.config.cat_host.clone_from(&cfg.host);
            app.config.cat_port = cfg.port;
            app.config.cat_auto_start_rigctld = cfg.auto_start_rigctld;
            app.config.cat_serial_port.clone_from(&cfg.serial_port);
            app.config.cat_baud_rate = cfg.baud_rate;
            // Nazwa zamiast numeru (stare ustawienia) nie zmienia modelu wybranego dawniej.
            if let Ok(id) = cfg.rig_model.trim().parse() {
                app.config.cat_rig_id = id;
                let name = hamlib_model_name(&cfg.rig_model);
                app.config.cat_rig_model = name.unwrap_or_else(|| format!("ID {id}"));
            }
        }
        RigBackendConfig::Flrig(cfg) => {
            app.config.cat_host.clone_from(&cfg.host);
            app.config.cat_port = cfg.port;
        }
        RigBackendConfig::Tci(cfg) => {
            app.config.tci_host.clone_from(&cfg.host);
            app.config.tci_port = cfg.port;
        }
        RigBackendConfig::Icom(cfg) => {
            app.config.cat_serial_port.clone_from(&cfg.port_name);
            app.config.cat_baud_rate = cfg.baud_rate;
        }
        RigBackendConfig::Kenwood(cfg) => match &cfg.transport {
            KenwoodTransportConfig::Serial {
                port_name,
                baud_rate,
            } => {
                app.config.cat_serial_port.clone_from(port_name);
                app.config.cat_baud_rate = *baud_rate;
            }
            KenwoodTransportConfig::Lan { host, port } => {
                app.config.cat_host.clone_from(host);
                app.config.cat_port = *port;
            }
        },
        RigBackendConfig::Yaesu(cfg) => {
            app.config.cat_serial_port.clone_from(&cfg.port_name);
            app.config.cat_baud_rate = cfg.baud_rate;
        }
        RigBackendConfig::Elecraft(cfg) => match &cfg.transport {
            ElecraftTransportConfig::Serial {
                port_name,
                baud_rate,
            } => {
                app.config.cat_serial_port.clone_from(port_name);
                app.config.cat_baud_rate = *baud_rate;
            }
            ElecraftTransportConfig::Tcp { host, port } => {
                app.config.cat_host.clone_from(host);
                app.config.cat_port = *port;
            }
        },
        RigBackendConfig::FlexRadio(cfg) => {
            if let FlexRadioConnectionConfig::Manual { host, port } = &cfg.connection {
                app.config.cat_host.clone_from(host);
                app.config.cat_port = *port;
            }
        }
    }
}

#[cfg(test)]
mod sync_legacy_tests {
    use super::*;

    /// STAGE-V141 #10 (D-26): na Linuksie paczki nie zawierają Hamlib, więc wartość "bundled"
    /// nie jest opisywana jako „Wbudowany”; na Windows (Portable ZIP z `rigctld.exe`) — bez zmian.
    #[test]
    fn hamlib_bundled_source_label_depends_on_the_platform() {
        use crate::core::i18n::{Language, tr};

        assert_eq!(
            hamlib_bundled_source_label(true),
            key::CAT_SETTINGS_HAMLIB_SOURCE_BUNDLED
        );
        assert_eq!(
            hamlib_bundled_source_label(false),
            key::CAT_SETTINGS_HAMLIB_SOURCE_PROGRAM_DIR
        );
        assert_eq!(
            tr(hamlib_bundled_source_label(true), Language::Pl),
            "📦 Wbudowany (załączony z programem)"
        );
        assert_eq!(
            tr(hamlib_bundled_source_label(false), Language::Pl),
            "🔍 Automatycznie (katalog programu, potem PATH)"
        );
        for lang in Language::ALL {
            let linux = tr(hamlib_bundled_source_label(false), lang);
            assert!(!linux.contains('📦'), "{lang:?}: `{linux}`");
            assert!(linux.contains("PATH"), "{lang:?}: `{linux}`");
            assert_ne!(linux, tr(key::CAT_SETTINGS_HAMLIB_SOURCE_SYSTEM, lang));
            assert!(tr(hamlib_bundled_source_label(true), lang).contains('📦'));
        }
        // Bieżąca kompilacja wybiera etykietę swojej platformy.
        let current = hamlib_bundled_source_label(cfg!(target_os = "windows"));
        if cfg!(target_os = "windows") {
            assert_eq!(current, key::CAT_SETTINGS_HAMLIB_SOURCE_BUNDLED);
        } else {
            assert_eq!(current, key::CAT_SETTINGS_HAMLIB_SOURCE_PROGRAM_DIR);
        }
    }

    /// Zmiana etykiety nie zmienia formatu konfiguracji: "bundled"/"system" wczytują się i
    /// zapisują bez zmian, brak pola daje domyślne "bundled".
    #[test]
    fn hamlib_source_values_round_trip_unchanged_in_both_config_formats() {
        let mut app_config = serde_json::to_value(crate::core::station::AppConfig::default())
            .expect("serialize AppConfig");
        assert_eq!(app_config["cat_hamlib_source"], "bundled");
        for value in ["bundled", "system"] {
            app_config["cat_hamlib_source"] = serde_json::Value::from(value);
            let parsed: crate::core::station::AppConfig =
                serde_json::from_value(app_config.clone()).expect("legacy AppConfig loads");
            assert_eq!(parsed.cat_hamlib_source, value);
            assert_eq!(
                serde_json::to_value(&parsed).unwrap()["cat_hamlib_source"],
                value
            );
        }
        app_config
            .as_object_mut()
            .unwrap()
            .remove("cat_hamlib_source");
        let parsed: crate::core::station::AppConfig =
            serde_json::from_value(app_config).expect("AppConfig without the field loads");
        assert_eq!(parsed.cat_hamlib_source, "bundled");

        let mut backend = serde_json::to_value(HamlibBackendConfig::default()).unwrap();
        assert_eq!(backend["hamlib_source"], "bundled");
        for value in ["bundled", "system"] {
            backend["hamlib_source"] = serde_json::Value::from(value);
            let parsed: HamlibBackendConfig = serde_json::from_value(backend.clone()).unwrap();
            assert_eq!(parsed.hamlib_source, value);
            assert_eq!(
                serde_json::to_value(&parsed).unwrap()["hamlib_source"],
                value
            );
        }
        backend.as_object_mut().unwrap().remove("hamlib_source");
        let parsed: HamlibBackendConfig = serde_json::from_value(backend).unwrap();
        assert_eq!(parsed.hamlib_source, "bundled");
    }

    fn rig(backend: RigBackendConfig) -> RigConfig {
        RigConfig {
            id: RigId::new("rig-1").unwrap(),
            enabled: true,
            display_name: "rig-1".to_string(),
            backend,
            poll_interval_ms: 200,
            command_timeout_ms: 1500,
        }
    }

    #[test]
    fn rigctld_auto_start_is_cleared_for_non_hamlib_backends() {
        let mut app = gui_test_app();
        app.config.cat_auto_start_rigctld = true;
        sync_legacy_fields_from_rig(
            &mut app,
            &rig(RigBackendConfig::Tci(
                crate::cat::config::TciConfig::default(),
            )),
        );
        assert!(!app.config.cat_auto_start_rigctld);

        let hamlib = HamlibBackendConfig {
            auto_start_rigctld: true,
            ..HamlibBackendConfig::default()
        };
        sync_legacy_fields_from_rig(&mut app, &rig(RigBackendConfig::Hamlib(hamlib)));
        assert!(app.config.cat_auto_start_rigctld);

        sync_legacy_fields_from_rig(
            &mut app,
            &rig(RigBackendConfig::Icom(
                crate::cat::config::IcomConfig::default(),
            )),
        );
        assert!(!app.config.cat_auto_start_rigctld);
    }

    fn render_rotor(app: &mut SpLogApp) -> std::time::Duration {
        let ctx = egui::Context::default();
        let started = std::time::Instant::now();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            render_rotor_section(app, ui, crate::core::i18n::Language::En);
            render_hamlib_daemon_hint(
                app,
                ui,
                HamlibDaemon::Rigctld,
                crate::core::i18n::Language::En,
            );
        });
        output.textures_delta.clear();
        started.elapsed()
    }

    /// D-26: panel rotora i radia czyta zapamiętany wynik wykrywania (bez wątku i bez I/O),
    /// a brak wyniku uruchamia wykrywanie w tle, nie wstrzymując klatki.
    #[test]
    fn v141_hamlib_hints_render_from_the_cached_detection_only() {
        use crate::cat::hamlib_tools::{DaemonLookup, DaemonProbe};
        let mut app = gui_test_app();
        let key = DaemonLookupKey::new(
            &app.config.cat_hamlib_source,
            &app.config.cat_custom_rigctld_path,
        );
        for lookup in [
            DaemonLookup {
                flatpak: true,
                ..DaemonLookup::default()
            },
            DaemonLookup::default(),
            DaemonLookup {
                rigctld: Some(std::path::PathBuf::from("/usr/bin/rigctld")),
                rotctld: Some(std::path::PathBuf::from("/usr/bin/rotctld")),
                flatpak: false,
            },
        ] {
            app.cat.hamlib.daemons = DaemonProbe::with_result(key.clone(), lookup);
            for _ in 0..3 {
                render_rotor(&mut app);
            }
            assert!(
                !app.cat.hamlib.daemons.is_checking(),
                "a cached result must not start another detection"
            );
        }

        app.cat.hamlib.daemons = DaemonProbe::default();
        let frame = render_rotor(&mut app);
        assert!(
            app.cat.hamlib.daemons.is_checking()
                || app.cat.hamlib.daemons.poll(&key, || {}).is_some(),
            "the first frame starts the background detection"
        );
        assert!(
            frame < std::time::Duration::from_secs(1),
            "the frame does not wait for the detection ({frame:?})"
        );
    }
}
