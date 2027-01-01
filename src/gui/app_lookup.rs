// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cat::rig::{PanadapterSpot, RigCommand};
use crate::cat::tune::{SplitRequest, TuneRequest};
use crate::cluster::spot_awards::{SpotAward, SpotRefs};
use crate::cluster::spot_info::{self, SplitHint};
use crate::cluster::telnet::DxSpot;
use crate::core::awards::{AwardsEngine, QsoAwardStatus};
use crate::core::call_suggestions::is_pattern;
use crate::core::geo::{calculate_bearing_deg, calculate_distance_km, locator_to_coordinates};
use crate::core::log_index::loader::steps;
use crate::gui::state::entry::{Autofill, CorrespondentFields};
use crate::gui::state::manual_time::LiveAction;

/// Cała referencja IOTA, np. `EU-001`.
fn is_whole_iota(text: &str) -> bool {
    matches!(text.as_bytes(), [a, b, b'-', c, d, e]
        if [a, b].iter().all(|x| x.is_ascii_alphabetic())
            && [c, d, e].iter().all(|x| x.is_ascii_digit()))
}

/// Cały kod gminy PGA, np. `WR01`.
fn is_whole_pga(text: &str) -> bool {
    matches!(text.as_bytes(), [a, b, c, d]
        if [a, b].iter().all(|x| x.is_ascii_alphabetic())
            && [c, d].iter().all(|x| x.is_ascii_digit()))
}

impl SpLogApp {
    /// Ustawia współrzędne spotu z bazy prefiksów — raz, przy przyjęciu spotu (F-03), zamiast
    /// w każdej klatce mapy świata.
    pub(crate) fn locate_spot(&self, spot: &mut DxSpot) {
        // Serwis WWFF podaje położenie samego obszaru.
        if spot.coords.is_some() {
            return;
        }
        spot.coords = self
            .services
            .prefix_matcher
            .lookup(&spot.dx_call)
            .map(|info| [info.latitude, info.longitude]);
    }

    /// Odległość od stacji operatora do skimmera RBN, który zgłosił spot — raz, przy przyjęciu
    /// spotu; bez lokatora stacji albo dla nieznanego prefiksu pozostaje nieznana.
    pub(crate) fn locate_skimmer(&self, spot: &mut DxSpot) {
        let Some(rbn) = spot.rbn.as_mut() else {
            return;
        };
        let call = crate::cluster::rbn::skimmer_base_call(&rbn.skimmer);
        rbn.distance_km = self
            .distance_to_callsign_km(call)
            .map(|km| km.round() as u32);
    }

    /// Odległość (km) od lokatora stacji do środka kraju znaku (z pliku krajów); `None` bez
    /// lokatora stacji albo dla nieznanego prefiksu.
    pub(super) fn distance_to_callsign_km(&self, callsign: &str) -> Option<f64> {
        let mine = locator_to_coordinates(&self.config.station.gridsquare).ok()?;
        let info = self.services.prefix_matcher.lookup(callsign)?;
        let there = crate::core::geo::Coordinates::new(info.latitude, info.longitude);
        Some(calculate_distance_km(mine, there)).filter(|km| km.is_finite())
    }

    /// Aktualizuje podpowiedzi SCP, rozpoznanie DXCC, azymut i dystans po wpisaniu znaku
    pub fn on_callsign_changed(&mut self) {
        let clean = self.entry.callsign.trim().to_uppercase();
        self.entry.forget_autofill_of_other_call(&clean);
        if let Some(manual) = &mut self.entry.manual {
            manual.touch(self.feeds.clock.now().unix);
        }
        self.forget_history_of_other_call(&clean);
        self.gui.dialogs.photo_viewer_dialog.follow_callsign(&clean);
        self.entry.lookup.command_done.clear();
        // Polecenie albo liczba to nie znak: bez podpowiedzi i zapytań do internetu. Wzór z `?`
        // ma tylko podpowiedzi.
        let pattern = is_pattern(&clean);
        if clean.is_empty() || pattern || crate::core::entry_command::is_not_a_callsign(&clean) {
            self.entry.lookup.debounce_until = None;
            self.entry.lookup.qsl_manager_record = None;
            self.entry.suggestions.list.clear();
            self.entry.forget_country();
            self.entry.lookup.clubs.clear();
            self.entry.past_qsos_for_active_call.clear();
            if pattern {
                self.refresh_call_suggestions(&clean);
            }
            return;
        }

        // 1. Podpowiedzi stacji: spoty, Call History, dziennik i MASTER.SCP
        self.refresh_call_suggestions(&clean);

        // 2. Kluby krótkofalarskie (SP-OTC, PGA, SKCC, CWOPS, FOC)
        self.entry.lookup.clubs = crate::core::clubs::ClubRegistry::check(&clean);

        // 3. Rozpoznanie DXCC, stref i estymacja propagacji
        if let Some(info) = self.services.prefix_matcher.lookup(&clean) {
            let dx_coords = crate::core::geo::Coordinates::new(info.latitude, info.longitude);
            if let Ok(my_coords) = locator_to_coordinates(&self.config.station.gridsquare) {
                self.entry.active_distance_km = calculate_distance_km(my_coords, dx_coords);
                self.entry.active_bearing_deg = calculate_bearing_deg(my_coords, dx_coords);

                self.entry.active_propagation = self.propagation_between(my_coords, dx_coords);
            }

            self.entry.lookup.polish_district = AwardsEngine::get_polish_district(&clean);

            self.entry.active_award_status = self.award_status_of(&clean, &info);
            self.entry.active_prefix_info = Some(info);
        } else {
            self.entry.forget_country();
            self.recalculate_distance_from_grid();
        }

        // 3. Poprzednie łączności z tą stacją — interner znaków `LogIndex` (F-01): nieznany znak
        //    kosztuje O(1) bez bazy; trafienie czyta tylko swoje wiersze przez pulę RO.
        {
            let prevs = self.previous_qsos(&clean);
            if let Some(last) = prevs.first() {
                let mut data = CorrespondentFields::from_qso(last);
                if self.config.compact_hud_mode {
                    data = data.for_mini_hud(self.config.hud_operating_bar);
                }
                self.autofill_empty_fields(&clean, data);
            }
            self.entry.past_qsos_for_active_call = prevs;
        }

        // 4. Baza managerów QSL (tabele użytkownika)
        let mgr_rec = crate::core::reference::loader::user_tables()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .find_manager(&clean);
        if let Some(mgr_rec) = mgr_rec {
            self.autofill_empty_fields(&clean, CorrespondentFields::from_manager(&mgr_rec.manager));
            self.entry.lookup.qsl_manager_record = Some(mgr_rec);
        } else {
            self.entry.lookup.qsl_manager_record = None;
        }

        // 5. Baza Callbook (tabele użytkownika)
        if clean.len() >= 3
            && let Some(cb_data) = self.services.local_callbook.lookup(&clean)
        {
            self.autofill_empty_fields(&clean, cb_data.into());
        }

        // 7. Jeśli włączono automatyczne pobieranie z serwisów online (HamQTH / Callook / QRZ)
        //    i znak ma min. 3 znaki — opóźnij o 600 ms (debounce), aby nie spamować zapytań przy szybkim pisaniu.
        if self.config.qrz_auto_lookup && clean.len() >= 3 {
            self.entry.lookup.debounce_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
        }
    }

    /// Status dyplomów dla znaku z formularza, na jego paśmie i emisji. Dopóki dyplomy się
    /// wczytują, nie ma go wcale: pusty dziennik oznaczałby, że wszystko jest nowe.
    fn award_status_of(
        &self,
        callsign: &str,
        info: &crate::core::prefix::PrefixInfo,
    ) -> Option<QsoAwardStatus> {
        if self.log.pending_steps & steps::AWARDS != 0 {
            return None;
        }
        let awards = self.services.awards();
        // M-07: „nowa gmina PGA” dotyczy gminy korespondenta z formularza, nie własnej
        // gminy operatora (`station.pga_gmina`).
        let correspondent_pga = self.entry.pga.trim();
        // Referencja w trakcie pisania nie jest jeszcze żadną referencją, więc nie jest też nowa.
        let iota = Some(self.entry.iota.trim()).filter(|iota| is_whole_iota(iota));
        Some(awards.check_status_full(
            callsign,
            &self.entry.band,
            &self.entry.mode,
            Some(info.dxcc),
            Some(correspondent_pga).filter(|pga| is_whole_pga(pga)),
            Some(info.cqz),
            if self.entry.state.trim().is_empty() {
                None
            } else {
                Some(self.entry.state.trim())
            },
            Some(&info.continent),
            iota,
        ))
    }

    /// Prognoza propagacji między dwoma miejscami, teraz i na paśmie z formularza.
    fn propagation_between(
        &self,
        my_coords: crate::core::geo::Coordinates,
        dx_coords: crate::core::geo::Coordinates,
    ) -> Option<crate::core::propagation::PropagationForecast> {
        let now = jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::now());
        let utc_hour = now.hour() as f64 + (now.minute() as f64) / 60.0;
        let day_of_year = now.day_of_year() as u32;
        let freq_mhz =
            crate::core::propagation::band_to_center_mhz(&self.entry.band).unwrap_or(14.175);
        self.solar.indices().ok().map(|indices| {
            crate::core::propagation::PropagationEngine::calculate(
                my_coords,
                dx_coords,
                freq_mhz,
                indices.sfi,
                indices.k_index,
                utc_hour,
                day_of_year,
            )
        })
    }

    /// Status dyplomów i propagacja zależą od pól formularza i dziennika, a te zmienia operator,
    /// radio, spot, polecenie i wczytywanie w tle. Klatka porównuje tylko kilka krótkich tekstów.
    pub(crate) fn refresh_slot_status(&mut self) {
        let (entry, lookup) = (&self.entry, &self.entry.lookup);
        let slot_changed =
            lookup.assessed_slot.0 != entry.band || lookup.assessed_slot.1 != entry.mode;
        let seen = &lookup.assessed_awards;
        let loaded = self.log.pending_steps & steps::AWARDS == 0;
        let awards_changed = seen.state != entry.state
            || seen.iota != entry.iota
            || seen.pga != entry.pga
            || seen.index_stamp != self.log.index_stamp
            || seen.loaded != loaded;
        if !slot_changed && !awards_changed {
            return;
        }
        self.entry.lookup.assessed_slot = (self.entry.band.clone(), self.entry.mode.clone());
        self.entry.lookup.assessed_awards = crate::gui::state::entry::AssessedAwards {
            state: self.entry.state.clone(),
            iota: self.entry.iota.clone(),
            pga: self.entry.pga.clone(),
            index_stamp: self.log.index_stamp,
            loaded,
        };
        let Some(info) = self.entry.active_prefix_info.clone() else {
            return;
        };
        let callsign = self.entry.callsign.trim().to_uppercase();
        self.entry.active_award_status = self.award_status_of(&callsign, &info);
        if !slot_changed {
            return;
        }
        let Ok(mine) = locator_to_coordinates(&self.config.station.gridsquare) else {
            return;
        };
        let country = crate::core::geo::Coordinates::new(info.latitude, info.longitude);
        // Lokator stacji jest dokładniejszy niż środek kraju.
        let there = Some(&self.entry.grid)
            .filter(|grid| grid.len() >= 4)
            .and_then(|grid| locator_to_coordinates(grid).ok())
            .unwrap_or(country);
        self.entry.active_propagation = self.propagation_between(mine, there);
    }

    /// Uzupełnia puste pola danymi stacji `callsign` i przelicza odległość po nowym lokatorze.
    fn autofill_empty_fields(&mut self, callsign: &str, data: CorrespondentFields) {
        if self.entry.autofill(callsign, data, Autofill::OnlyEmpty) {
            self.recalculate_distance_from_grid();
        }
    }

    /// Wywołuje automatyczny lookup online po upływie debounce'a (wołane co klatkę w update()).
    pub fn process_debounced_lookup(&mut self) {
        if let Some(deadline) = self.entry.lookup.debounce_until
            && std::time::Instant::now() >= deadline
        {
            self.entry.lookup.debounce_until = None;
            let clean = self.entry.callsign.trim().to_uppercase();
            if self.config.qrz_auto_lookup && clean.len() >= 3 {
                self.lookup_active_callsign_online();
            }
        }
    }

    pub fn recalculate_distance_from_grid(&mut self) {
        if self.entry.grid.len() >= 4
            && let (Ok(p1), Ok(p2)) = (
                locator_to_coordinates(&self.config.station.gridsquare),
                locator_to_coordinates(&self.entry.grid),
            )
        {
            self.entry.active_distance_km = calculate_distance_km(p1, p2);
            self.entry.active_bearing_deg = calculate_bearing_deg(p1, p2);

            self.entry.active_propagation = self.propagation_between(p1, p2);
        }
    }

    pub fn lookup_active_callsign_online(&mut self) {
        let call = self.entry.callsign.trim().to_uppercase();
        if call.is_empty()
            || is_pattern(&call)
            || crate::core::entry_command::is_not_a_callsign(&call)
        {
            return;
        }

        // Natychmiastowe sprawdzenie lokalnej bazy (tabele użytkownika)
        if let Some(cb_data) = self.services.local_callbook.lookup(&call) {
            if self
                .entry
                .autofill(&call, cb_data.into(), Autofill::Refresh)
            {
                self.recalculate_distance_from_grid();
            }
            self.gui.chrome.status_message = Some(
                crate::core::i18n::Msg::new(crate::core::i18n::key::CALLBOOK_LOCAL_FOUND)
                    .arg("call", &call)
                    .text(self.gui.appearance.language),
            );
        }

        let lc = self.services.local_callbook.clone();
        let hamqth_u = self.config.hamqth_username.clone();
        let hamqth_p = self.config.hamqth_password.clone();
        let qrz_u = self.config.qrz_username.clone();
        let qrz_p = self.config.qrz_password.clone();
        let priority = self.config.callbook_priority.clone();
        let tx = self.runtime.qrz_lookup_tx.clone();

        tokio::spawn(async move {
            if let Some(data) = crate::cloud::callbook::fetch_callsign_data(
                call, lc, hamqth_u, hamqth_p, qrz_u, qrz_p, &priority,
            )
            .await
            {
                let _ = tx.send(data);
            }
        });
    }

    /// Ustawia pole formularza QSO na podstawie nazwy (akcja `set_qso_field`).
    pub(crate) fn apply_qso_field(&mut self, field: &str, value: &str) {
        match field.to_lowercase().as_str() {
            "callsign" => self.set_callsign_from_plugin(value),
            "name" => self.entry.name = value.to_string(),
            "qth" => self.entry.qth = value.to_string(),
            "gridsquare" | "grid" => self.entry.grid = value.to_string(),
            "rst_sent" => self.entry.rst_sent = value.to_string(),
            "rst_rcvd" => self.entry.rst_rcvd = value.to_string(),
            "comment" => self.entry.comment = value.to_string(),
            // F-19: pola bez prefiksu MY_ opisują korespondenta, pola MY_* własną stację.
            "sota_ref" | "sota" => {
                self.entry.sota = value.to_string();
                self.refresh_new_references();
            }
            "pota_ref" | "pota" => {
                self.entry.pota = value.to_string();
                self.refresh_new_references();
            }
            "wwff_ref" | "wwff" => {
                self.entry.wwff = value.to_string();
                self.refresh_new_references();
            }
            "my_sota_ref" | "my_sota" => self.entry.my_refs.sota = value.to_string(),
            "my_pota_ref" | "my_pota" => self.entry.my_refs.pota = value.to_string(),
            "my_wwff_ref" | "my_wwff" => self.entry.my_refs.wwff = value.to_string(),
            "pga_ref" | "pga" => self.entry.pga = value.to_string(),
            "iota" => self.entry.iota = value.to_string(),
            "state" => self.entry.state = value.to_string(),
            _ => {}
        }
    }

    /// Znak ustawiony przez wtyczkę idzie tą samą drogą co znak operatora: kraj, dane stacji,
    /// podpowiedzi i zaplanowane zapytanie. Powtórzenie tego samego znaku nic nie uruchamia,
    /// a zmiana znaku nie wysyła zdarzenia do wtyczek, więc wtyczka nie zrobi pętli.
    fn set_callsign_from_plugin(&mut self, value: &str) {
        let callsign = value.trim().to_uppercase();
        if self.entry.callsign.trim().to_uppercase() == callsign {
            return;
        }
        // Wtyczka ustawia tylko znak: nie może podstawić polecenia, które operator zatwierdzi.
        if crate::core::entry_command::is_not_a_callsign(&callsign) {
            log::warn!("plugin callsign ignored, it is a command or a number: {callsign:?}");
            return;
        }
        self.entry.callsign = callsign;
        self.on_callsign_changed();
    }

    /// Okno zdjęcia stacji. Zdjęcie należy do znaku w formularzu, także po jego wyczyszczeniu
    /// (zapis QSO, `Esc`), które nie przechodzi przez [`Self::on_callsign_changed`].
    pub(crate) fn show_photo_viewer(&mut self, ctx: &eframe::egui::Context) {
        let lang = self.gui.appearance.language;
        let dialog = &mut self.gui.dialogs.photo_viewer_dialog;
        dialog.follow_callsign(&self.entry.callsign);
        dialog.show(ctx, lang);
    }

    /// Przyjmuje zapytanie POTA (akcja `pota_lookup`). Wtyczka może poprosić o wiele naraz,
    /// więc powtórzenia i nadmiar odpadają, a zapytania idą po jednym (`G-08-MED-05`).
    pub(crate) fn trigger_pota_lookup(&mut self, reference: &str) {
        const MAX_WAITING: usize = 16;
        let queue = &mut self.plugins_ui.lookup_queue;
        if let Some(reference) = crate::plugins::lookups::clean_reference(reference)
            && !queue.contains(&reference)
            && queue.len() < MAX_WAITING
        {
            queue.push_back(reference);
        }
        self.start_next_pota_lookup();
    }

    /// Wysyła następne zapytanie POTA, jeśli żadne nie trwa.
    pub(crate) fn start_next_pota_lookup(&mut self) {
        if self.plugins_ui.lookup_rx.is_some() {
            return;
        }
        let Some(reference) = self.plugins_ui.lookup_queue.pop_front() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.plugins_ui.lookup_rx = Some(rx);
        tokio::spawn(async move {
            let result = match crate::plugins::lookups::lookup_pota(&reference).await {
                Ok(info) => crate::plugins::bridge::PluginLookupResult::Pota {
                    reference: info.reference,
                    name: info.name,
                    active: info.active,
                },
                Err(e) => crate::plugins::bridge::PluginLookupResult::Error(e.to_string()),
            };
            let _ = tx.send(result);
        });
    }

    /// Akcja `sota_lookup`: serwis SOTA wymaga wcześniejszej zgody na łączenie się programów,
    /// więc do tego czasu wtyczka dostaje od razu odpowiedź z powodem, bez zapytania w sieci.
    pub(crate) fn trigger_sota_lookup(&mut self, reference: &str) {
        if reference.trim().is_empty() {
            return;
        }
        let reason = tr(key::SOTA_DATA_OFF, self.gui.appearance.language);
        self.show_lookup_error(reason);
    }

    pub fn tune_to_spot(&mut self, dx_call: &str, freq_khz: f64, band: &str) {
        if self.asks_to_go_live(LiveAction::Again) {
            return;
        }
        // Ustaw znak, pasmo i częstotliwość lokalnie
        self.entry.callsign = dx_call.to_string();
        self.entry.band = band.to_string();
        let freq_hz = (freq_khz * 1000.0) as u64;
        self.set_vfo_frequency(freq_hz);
        self.on_callsign_changed();
        self.focus_qso_entry();
        self.gui.chrome.status_message = Some(
            Msg::new(key::CLUSTER_AUTO_TUNE_STATUS)
                .arg("call", dx_call)
                .arg("freq", format!("{freq_khz:.1}"))
                .text(self.gui.appearance.language),
        );
    }

    /// Odznaka spotu klastra: status do dyplomów z [`Self::spot_rating`], także w zawodach
    /// (pluginy, `on_spot_badge`).
    pub fn cluster_spot_badge(&mut self, spot: &DxSpot) -> SpotBadgeKind {
        SpotBadgeKind::from(self.spot_rating(spot).assessment.need)
    }

    /// Nanosi spot z bieżącego pasma na panoramę SDR (TCI, FlexRadio), jeśli włączono to
    /// w ustawieniach spotów. Kolor odpowiada statusowi spotu, w zawodach — statusowi zawodów.
    pub fn show_spot_on_sdr(&mut self, spot: &DxSpot) {
        let settings = &self.config.cluster_spots;
        if !settings.show_on_sdr || spot.band != self.entry.live_band() {
            return;
        }
        let lifetime_secs = u32::try_from(settings.max_age_secs()).unwrap_or(u32::MAX);
        let rx_hz = spot_info::spot_freq_hz(spot.frequency_khz);
        if rx_hz == 0 {
            return;
        }
        let tx_hz = match spot_info::split_hint(&spot.comment, rx_hz) {
            Some(SplitHint::Tx(tx_hz)) => Some(tx_hz),
            _ => None,
        };
        let mode = self.spot_mode(spot).map(|m| m.log_mode().to_string());
        let mark = self.spot_rating(spot).mark();
        let color_argb = self.sdr_spot_color(mark);
        // Ograniczona kolejka (H-04): seria spotów z klastra nie opóźnia zwolnienia PTT;
        // nadmiar ponad pojemność kolejki jest pomijany.
        let _ = self
            .cat
            .runtime
            .show_spot(RigCommand::ShowSpot(Box::new(PanadapterSpot {
                callsign: spot.dx_call.clone(),
                rx_hz,
                tx_hz,
                mode,
                color_argb,
                spotter: spot.spotter.clone(),
                comment: spot.comment.clone(),
                lifetime_secs,
            })));
    }

    /// Usuwa spoty z panoramy SDR razem z listą klastra.
    pub fn clear_sdr_spots(&self) {
        // Ta sama kolejka co spoty, aby czyszczenie nie wyprzedziło spotów czekających
        // w kolejce; przy pełnej kolejce czyszczenie i tak trafia do radia.
        if self.config.cluster_spots.show_on_sdr
            && !self.cat.runtime.show_spot(RigCommand::ClearSpots)
        {
            self.cat.runtime.execute_cmd(RigCommand::ClearSpots);
        }
    }

    /// Azymut z lokatora stacji na stację DX (z pliku krajów); `None` bez lokatora stacji
    /// albo dla nieznanego prefiksu.
    pub fn bearing_to_callsign(&self, callsign: &str) -> Option<f32> {
        let info = self.services.prefix_matcher.lookup(callsign)?;
        let mine = locator_to_coordinates(&self.config.station.gridsquare).ok()?;
        let dx = crate::core::geo::Coordinates::new(info.latitude, info.longitude);
        let bearing = calculate_bearing_deg(mine, dx) as f32;
        bearing.is_finite().then_some(bearing)
    }

    /// Strojenie na spot, wspólne dla listy klastra, panoramy, mapy świata i okna zawodów: znak,
    /// pasmo i referencje POTA/SOTA do formularza, częstotliwość, emisja i split do radia jedną
    /// sekwencją, opcjonalnie obrót anteny.
    pub fn tune_to_cluster_spot(&mut self, spot: &DxSpot) {
        if self.asks_to_go_live(LiveAction::Spot(Box::new(spot.clone()))) {
            return;
        }
        let settings = self.config.cluster_spots.clone();
        let freq_hz = spot_info::spot_freq_hz(spot.frequency_khz);
        if freq_hz == 0 {
            return;
        }
        let mode = if settings.tune_sets_mode {
            self.spot_mode(spot)
        } else {
            None
        };
        let split = if settings.tune_sets_split {
            spot_info::split_hint(&spot.comment, freq_hz)
        } else {
            None
        };
        let rig_setting = mode.as_ref().and_then(|m| m.rig_setting(freq_hz));
        let split_request = match split {
            Some(SplitHint::Tx(tx_hz)) => SplitRequest::On(tx_hz),
            _ if settings.tune_sets_split && self.cat.rig_state.split_enabled => SplitRequest::Off,
            _ => SplitRequest::Keep,
        };

        self.entry.callsign.clone_from(&spot.dx_call);
        self.entry.band = crate::core::bandplan::get_band_by_freq(freq_hz)
            .map_or_else(|| spot.band.clone(), |band| band.name.to_string());
        if let Some(mode) = &mode {
            self.entry.mode = mode.log_mode().to_string();
        }
        self.tune_radio(TuneRequest {
            frequency_hz: freq_hz,
            mode: rig_setting.map(|(m, passband)| (m.to_string(), passband)),
            split: split_request,
        });

        self.on_callsign_changed();
        self.apply_spot_award_refs(spot);
        self.focus_qso_entry();
        let lang = self.gui.appearance.language;
        let mut status = Msg::new(key::CLUSTER_AUTO_TUNE_STATUS)
            .arg("call", &spot.dx_call)
            .arg("freq", format!("{:.1}", spot.frequency_khz))
            .text(lang);
        if let SplitRequest::On(tx_hz) = split_request {
            status.push_str(" · ");
            status.push_str(
                &Msg::new(key::CLUSTER_SPLIT_TX)
                    .arg("freq", format!("{:.1}", tx_hz as f64 / 1000.0))
                    .text(lang),
            );
        }
        self.gui.chrome.status_message = Some(status);
        if split == Some(SplitHint::UpUnspecified) {
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                tr(key::CLUSTER_SPLIT_UNSPECIFIED, lang).to_string(),
            );
        }
        if settings.rotor_follows_spot
            && let Some(azimuth) = self.bearing_to_callsign(&spot.dx_call)
        {
            self.rotate_antenna_to(azimuth.round());
        }
    }

    /// F-08 (tryb Hunter): referencje POTA, SOTA i WWFF **korespondenta** ze spotu — z serwisu
    /// programu albo z komentarza. Spot opisuje stację spotowaną, więc pola korespondenta
    /// dostają jej referencje (puste, gdy spot ich nie ma — poprzednia stacja nie zostawia
    /// swojego parku). Własne referencje (`my_refs`) to kontekst aktywacji Park-to-Park /
    /// Summit-to-Summit i nigdy nie są zmieniane spotem.
    pub fn apply_spot_award_refs(&mut self, spot: &DxSpot) {
        let callsign = self.entry.callsign.trim().to_uppercase();
        self.entry.set_spot_refs(&callsign, &SpotRefs::of(spot));
        self.refresh_new_references();
    }

    /// Które referencje korespondenta z formularza są nowe do dyplomu.
    pub(crate) fn refresh_new_references(&mut self) {
        let refs = self.entry.references().into_iter();
        // Wpis w trakcie pisania nie jest jeszcze referencją, więc nie jest też nową.
        let refs: Vec<SpotAward> = refs
            .filter(|(program, reference)| {
                crate::core::qso::reference_warning(*program, reference).is_none()
            })
            .map(|(program, reference)| SpotAward {
                program,
                reference: reference.to_string(),
            })
            .collect();
        self.entry.lookup.new_references = self.new_references(refs.iter()).cloned().collect();
    }

    /// Referencje, których nie ma w dzienniku; dopóki dyplomy się wczytują, żadna nie jest nowa.
    pub(crate) fn new_references<'a>(
        &self,
        refs: impl Iterator<Item = &'a SpotAward>,
    ) -> std::vec::IntoIter<&'a SpotAward> {
        let mut new: Vec<&SpotAward> = refs.collect();
        if new.is_empty() || self.log.pending_steps & steps::AWARDS != 0 {
            return Vec::new().into_iter();
        }
        let awards = self.services.awards();
        new.retain(|award| awards.is_new_reference(award.program, &award.reference));
        new.into_iter()
    }
}
