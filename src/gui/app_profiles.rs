// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przełączanie profilu układu razem z radiem, kluczem CW i wtyczkami (`v1.6.0` #2, `2B`).
//!
//! Profil z pliku wnosi same nazwy. Zanim cokolwiek poza układem się zmieni, operator widzi
//! listę zmian, a podczas nadawania przełączenie jest odrzucane.

use super::SpLogApp;
use crate::core::cw_keyer_settings::CwKeyerKind;
use crate::core::i18n::{Msg, key, tr};
use crate::core::profile_links::{
    CatSettings, ProfileChanges, SetChange, SetKind, apply_plugin_change,
};
use crate::core::station::{CwConfig, WorkspaceProfile};
use crate::gui::ptt_input::{PttActionSource, PttIntent, PttTransmitState};
use crate::gui::state::ToastSeverity;
use crate::gui::state::profiles::ProfileQuestion;
use crate::gui::workspace_profiles::apply_profile;
use std::time::{Duration, Instant};

/// Najdłuższe czekanie na radio, zanim klucz CW spróbuje się podłączyć i zgłosi błąd.
const CW_WAITS_FOR_RADIO: Duration = Duration::from_secs(10);
/// Najdłuższe czekanie na zwolnienie linii klucza i PTT, jak przy wyjściu z programu.
const KEYER_RELEASE: Duration = Duration::from_millis(500);

impl SpLogApp {
    /// Wczytane wtyczki, po nazwie.
    pub(crate) fn installed_plugins(&self) -> Vec<String> {
        let infos = self.services.plugin_engine.infos();
        let loaded = infos.iter().filter(|info| info.loaded);
        loaded.map(|info| info.name.clone()).collect()
    }

    /// Co profil zmieni poza układem okien.
    pub(crate) fn profile_changes(&mut self, profile: &WorkspaceProfile) -> ProfileChanges {
        // Makra są edytowane w stanie okna, a zapisywane razem z konfiguracją.
        self.config.cw.macros.clone_from(&self.cw.macros);
        ProfileChanges::of(profile, &self.config, &self.installed_plugins())
    }

    /// Stosuje profil. Gdy zmieniłby coś poza układem, najpierw pokazuje listę zmian.
    pub(crate) fn request_profile(&mut self, profile: &WorkspaceProfile) {
        let changes = self.profile_changes(profile);
        if changes.needs_question() {
            self.gui.profiles.question = Some(ProfileQuestion {
                profile: profile.clone(),
                changes,
            });
        } else {
            self.apply_layout(profile);
        }
    }

    fn apply_layout(&mut self, profile: &WorkspaceProfile) {
        apply_profile(self, profile);
        let text = Msg::new(key::WS_PROFILES_APPLIED_TOAST)
            .arg("name", &profile.name)
            .text(self.gui.appearance.language);
        self.gui.chrome.push_status_toast(ToastSeverity::Info, text);
    }

    /// Czy program nadaje albo nie wiadomo, czy nadajnik jest wyłączony.
    pub(crate) fn may_be_transmitting(&self) -> bool {
        let terminal = &self.gui.dialogs.cw_terminal_dialog;
        let telemetry = self.cat.connected && (self.cat.ptt_active || self.cat.rig_state.ptt);
        telemetry
            || self.ptt_transmit_state() != PttTransmitState::Idle
            || self.voice_keyer.tx.is_gated_active()
            || terminal.cw_lease_rig.is_some()
            || !terminal.buffer.queued_text.is_empty()
    }

    /// Odpowiedź na pytanie o profil: przełącz wszystko, sam układ albo nic.
    pub(crate) fn answer_profile_question(&mut self, answer: ProfileAnswer) {
        let Some(question) = self.gui.profiles.question.take() else {
            return;
        };
        match answer {
            ProfileAnswer::Cancel => {}
            ProfileAnswer::LayoutOnly => self.apply_layout(&question.profile),
            ProfileAnswer::Switch => {
                // Od pokazania listy ustawienia mogły się zmienić: operator zgadza się tylko
                // na to, co widział.
                let changes = self.profile_changes(&question.profile);
                let agreed = changes == question.changes;
                let question = ProfileQuestion {
                    changes,
                    ..question
                };
                if self.may_be_transmitting() {
                    self.warn(Msg::new(key::WS_LINKS_TRANSMITTING));
                    self.gui.profiles.question = Some(question);
                } else if agreed {
                    self.switch_profile(&question);
                } else {
                    self.gui.profiles.question = Some(question);
                }
            }
        }
    }

    fn switch_profile(&mut self, question: &ProfileQuestion) {
        let ProfileQuestion { profile, changes } = question;
        let sets = &self.config.station_sets;
        let cat = changes.cat.target().and_then(|name| {
            let set = sets.cat.iter().find(|set| set.name == name);
            set.map(|set| set.settings.clone())
        });
        let cw = changes.cw.target().and_then(|name| {
            let set = sets.cw.iter().find(|set| set.name == name);
            set.map(|set| set.settings.clone())
        });
        if cat.is_some() || cw.is_some() {
            self.switch_radio(cat, cw);
        }
        apply_plugin_change(&mut self.config, &changes.plugins);
        self.apply_disabled_plugins();
        if changes.unconfirmed {
            let mut profiles = self.config.workspace_profiles.iter_mut();
            let same = |stored: &&mut WorkspaceProfile| {
                stored.id == profile.id && stored.name == profile.name
            };
            if let Some(stored) = profiles.find(|stored| same(stored)) {
                stored.links_unconfirmed = false;
            }
        }
        for (change, what) in [
            (&changes.cat, key::WS_LINKS_CAT),
            (&changes.cw, key::WS_LINKS_CW),
        ] {
            if let SetChange::Missing(name) = change {
                let what = tr(what, self.gui.appearance.language);
                self.warn(
                    Msg::new(key::WS_LINKS_NOT_FOUND)
                        .arg("what", what)
                        .arg("name", name),
                );
            }
        }
        // Układ na końcu: zapisuje konfigurację i powiadamia wtyczki o nowym profilu.
        self.apply_layout(profile);
    }

    /// Zmienia ustawienia radia i klucza. Kolejność: przerwanie CW, `PTT OFF`, zatrzymanie CAT,
    /// nowe ustawienia. Wraca tylko to, co było włączone.
    fn switch_radio(&mut self, cat: Option<CatSettings>, cw: Option<CwConfig>) {
        let cat_was_on = self.cat.connected || self.cat.start_rx.is_some();
        let keyer_was_on = self.gui.dialogs.cw_terminal_dialog.keyer.is_some()
            || self.gui.profiles.reconnect_cw.is_some();
        self.stop_voice_keyer();
        self.abort_cw();
        self.shutdown_cw_keyer(KEYER_RELEASE);
        // Zwolnienie nadawania działa też przy otwartym oknie; bez nadawania nic nie wysyła.
        let _ = self.dispatch_ptt(PttActionSource::FocusLossRelease, PttIntent::RequestOff);
        if let Some(cat) = cat {
            if cat_was_on {
                self.stop_cat_service();
            }
            cat.write_to(&mut self.config);
            if cat_was_on {
                self.gui.profiles.cat_starting = true;
                self.start_cat_service();
                if self.cat.start_rx.is_none() {
                    self.report_cat_start_after_switch();
                }
            }
        }
        if let Some(cw) = cw {
            self.cw.macros.clone_from(&cw.macros);
            self.config.cw = cw;
        }
        self.gui.profiles.reconnect_cw = keyer_was_on.then(|| Instant::now() + CW_WAITS_FOR_RADIO);
    }

    /// Radio z nowego profilu nie odpowiedziało: program mówi o tym i nie wraca do starego.
    pub(crate) fn report_cat_start_after_switch(&mut self) {
        if std::mem::take(&mut self.gui.profiles.cat_starting) && !self.cat.connected {
            let reason = self.cat.test_result.clone().unwrap_or_default();
            self.fail(Msg::new(key::WS_LINKS_CAT_FAILED).arg("err", reason));
        }
    }

    /// Podłącza klucz CW po zmianie profilu. Klucz, który nadaje przez radio, czeka na nie.
    pub(crate) fn poll_profile_switch(&mut self, ctx: &eframe::egui::Context) {
        let Some(deadline) = self.gui.profiles.reconnect_cw else {
            return;
        };
        let through_radio = matches!(
            self.config.cw.keyer.kind,
            CwKeyerKind::Hamlib | CwKeyerKind::Tci | CwKeyerKind::FlexCwx
        );
        let waits = through_radio && self.cat.start_rx.is_some() && !self.cat.connected;
        if waits && Instant::now() < deadline {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        self.gui.profiles.reconnect_cw = None;
        self.connect_cw_keyer();
    }

    /// Przekazuje silnikowi wtyczek listę wyłączonych.
    pub(crate) fn apply_disabled_plugins(&self) {
        let disabled = self.config.disabled_plugins.iter().cloned().collect();
        self.services.plugin_engine.set_disabled(disabled);
    }

    /// Zapisuje bieżące ustawienia jako zestaw o podanej nazwie.
    pub(crate) fn save_station_set(&mut self, kind: SetKind, name: &str) {
        self.config.cw.macros.clone_from(&self.cw.macros);
        if crate::core::profile_links::save_set(&mut self.config, kind, name) {
            self.save_station_config();
        }
    }
}

/// Odpowiedź na pytanie o profil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileAnswer {
    Switch,
    LayoutOnly,
    Cancel,
}
