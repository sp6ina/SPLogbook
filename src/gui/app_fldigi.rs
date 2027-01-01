// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Współpraca z FLDigi w aplikacji: start i stop odczytu, QSO zapisane w FLDigi, pobieranie pól
//! do formularza. FLDigi nadaje tylko z własnego okna.

use super::*;
use crate::core::ingest::IngestError;
use crate::digital::fldigi::FldigiClient;
use crate::digital::fldigi_link::{FldigiLogListener, FldigiReader, FldigiReading};
use crate::digital::fldigi_modes::form_mode;
use crate::digital::program_tuning::Tuning;
use crate::gui::state::ToastSeverity;
use crate::gui::state::fldigi::{FLDIGI_SOURCE, FldigiFetch, FldigiState, FormField};
use crate::gui::state::manual_time::LiveAction;

/// Najwięcej QSO z FLDigi zapisanych w jednej klatce; reszta czeka na następną.
const QSOS_PER_FRAME: usize = 8;

impl SpLogApp {
    /// Uruchamia i zatrzymuje odczyt i odbiór według ustawień. Wyłączone części nie mają zadania
    /// w tle ani gniazda.
    pub fn restart_fldigi(&mut self) {
        // Odbiór na tym samym porcie działa dalej: port zamykanego gniazda zwalnia się dopiero
        // po chwili, więc nowy odbiór mógłby go nie dostać (`D-09-MED-01`).
        let (log, port) = (self.config.fldigi.log, self.config.fldigi.log_port);
        let kept = self.digital.fldigi.log.take();
        let kept = kept.filter(|kept| log && kept.address.port() == port);
        self.stop_fldigi();
        let config = &self.config;
        let settings = &config.fldigi;
        let state = &mut self.digital.fldigi;
        if settings.read {
            let client = FldigiClient::new(config.fldigi_host.trim(), config.fldigi_port);
            state.reader = Some(FldigiReader::start(client));
        }
        if settings.log {
            state.log_port = Some(settings.log_port);
            match kept.map_or_else(|| FldigiLogListener::start(settings.log_port), Ok) {
                Ok(listener) => state.log = Some(listener),
                Err(e) => {
                    log::warn!("FLDigi log port {}: {e}", settings.log_port);
                    state.log_problem = Some(e.to_string());
                }
            }
        }
    }

    pub fn stop_fldigi(&mut self) {
        self.digital.fldigi = FldigiState::default();
        self.digital.tuning.forget(FLDIGI_SOURCE);
    }

    /// Nowy stan i nowe QSO z FLDigi.
    pub fn poll_fldigi(&mut self) {
        let state = &mut self.digital.fldigi;
        if let Some(reader) = &mut state.reader
            && reader.readings.has_changed().unwrap_or(false)
        {
            state.reading = reader.readings.borrow_and_update().clone();
            if state.reading.connected {
                let tuning = tuning_of(&state.reading);
                self.digital.tuning.report(FLDIGI_SOURCE, &tuning);
                self.apply_program_tuning();
            } else {
                self.digital.tuning.forget(FLDIGI_SOURCE);
            }
        }
        let form_call = self.entry.callsign.trim().to_uppercase();
        let fetch = &mut self.digital.fldigi.fetch;
        if (fetch.as_ref()).is_some_and(|fetch| fetch.form_call != form_call) {
            *fetch = None;
        }
        let mut saved = Vec::new();
        if let Some(log) = &mut self.digital.fldigi.log {
            while saved.len() < QSOS_PER_FRAME
                && let Ok(qso) = log.qsos.try_recv()
            {
                saved.push(qso);
            }
        }
        for qso in saved {
            if let Some(qso) = qso {
                self.handle_fldigi_qso(qso);
            } else {
                let text = tr(key::FLDIGI_UNREADABLE, self.lang()).to_string();
                self.report_error(text);
            }
        }
    }

    /// Zapisuje QSO, które operator zapisał w FLDigi.
    pub fn handle_fldigi_qso(&mut self, mut qso: QsoRecord) {
        let lang = self.lang();
        qso.journal_id = Some(self.active_journal.id.clone());
        // Zawody RTTY i PSK: QSO z FLDigi należą do trwającej sesji, jak te z WSJT-X.
        let uses_serial = qso.contest_id.is_none() && self.tag_contest_qso(&mut qso);
        let call = qso.callsign.clone();
        match self.ingest_qso(qso, QsoOrigin::Fldigi) {
            Ok(outcome) => {
                if uses_serial {
                    self.use_serial(&outcome.qso.band);
                }
                self.apply_post_effects(&outcome);
                let saved = Msg::new(key::FLDIGI_SAVED).arg("call", &call).text(lang);
                let (severity, text) = match &outcome.advisory_issue {
                    // Brakuje pola, którego FLDigi nie wysłał: operator musi o tym wiedzieć.
                    Some(issue) => {
                        let issue = issue.msg().text(lang);
                        (ToastSeverity::Warning, format!("{saved}. {issue}"))
                    }
                    None => (ToastSeverity::Success, saved),
                };
                self.gui.chrome.push_status_toast(severity, text);
                self.apply_stored_qso(&outcome.qso);
            }
            Err(IngestError::Duplicate) => {
                let text = Msg::new(key::FLDIGI_DUPLICATE).arg("call", &call);
                let chrome = &mut self.gui.chrome;
                chrome.push_status_toast(ToastSeverity::Info, text.text(lang));
            }
            Err(e) => {
                let text = Msg::new(key::FLDIGI_SAVE_ERROR).arg("e", &e).text(lang);
                self.report_error(text);
            }
        }
    }

    /// Pobiera pola z okna wpisu FLDigi. Pól wypełnionych przez operatora nie zmienia: o każde
    /// pyta osobno.
    pub fn fetch_from_fldigi(&mut self) {
        if self.asks_to_go_live(LiveAction::Fldigi) {
            return;
        }
        let lang = self.lang();
        self.digital.fldigi.fetch = None;
        let reading = self.digital.fldigi.reading.clone();
        let problem = if !reading.connected {
            Some(key::FLDIGI_NOT_CONNECTED)
        } else if reading.log.call.is_none() {
            Some(key::FLDIGI_NO_CALL)
        } else {
            None
        };
        if let Some(problem) = problem {
            let text = tr(problem, lang).to_string();
            let chrome = &mut self.gui.chrome;
            chrome.push_status_toast(ToastSeverity::Warning, text);
            return;
        }
        let call = reading.log.call.as_deref().unwrap_or_default();
        let call = call.trim().to_uppercase();
        let form_call = self.entry.callsign.trim().to_uppercase();
        let rest = values(&reading);
        if !form_call.is_empty() && form_call != call {
            // Pozostałe pola opisują inną stację, więc czekają na decyzję o znaku.
            self.digital.fldigi.fetch = Some(FldigiFetch {
                form_call,
                questions: vec![(FormField::Call, call)],
                rest,
            });
            return;
        }
        if form_call.is_empty() {
            for (field, value) in &rest {
                if matches!(field, FormField::Band | FormField::Mode) {
                    self.set_form_field(*field, value);
                }
            }
            self.set_form_field(FormField::Call, &call);
        }
        self.fill_from_fldigi(call, rest);
    }

    /// Wypełnia wolne pola, a o zajęte pyta.
    fn fill_from_fldigi(&mut self, form_call: String, rest: Vec<(FormField, String)>) {
        let mut questions = Vec::new();
        let missing: Vec<FormField> = [FormField::RstSent, FormField::RstRcvd]
            .into_iter()
            .filter(|report| rest.iter().all(|(field, _)| field != report))
            .collect();
        for (field, value) in rest {
            if self.form_field(field).eq_ignore_ascii_case(&value) {
                continue;
            }
            if self.is_free(field) {
                self.set_form_field(field, &value);
            } else {
                questions.push((field, value));
            }
        }
        let lang = self.lang();
        let mut text = Msg::new(key::FLDIGI_FETCHED)
            .arg("call", &form_call)
            .text(lang);
        for report in missing {
            let default = Msg::new(key::FLDIGI_NO_REPORT)
                .arg("field", tr(report.name(), lang))
                .arg("report", self.form_field(report));
            text = format!("{text}. {}", default.text(lang));
        }
        let chrome = &mut self.gui.chrome;
        chrome.push_status_toast(ToastSeverity::Info, text);
        self.digital.fldigi.fetch = (!questions.is_empty()).then_some(FldigiFetch {
            form_call,
            questions,
            rest: Vec::new(),
        });
    }

    /// Odpowiedź na pytanie o jedno pole.
    pub fn answer_fldigi(&mut self, field: FormField, replace: bool) {
        let Some(fetch) = &mut self.digital.fldigi.fetch else {
            return;
        };
        let Some(at) = fetch
            .questions
            .iter()
            .position(|(asked, _)| *asked == field)
        else {
            return;
        };
        let (_, value) = fetch.questions.remove(at);
        let rest = std::mem::take(&mut fetch.rest);
        if fetch.questions.is_empty() {
            self.digital.fldigi.fetch = None;
        }
        if replace {
            self.set_form_field(field, &value);
            if field == FormField::Call {
                self.fill_from_fldigi(value, rest);
            }
        }
    }

    pub(crate) fn form_field(&self, field: FormField) -> &str {
        let entry = &self.entry;
        match field {
            FormField::Call => &entry.callsign,
            FormField::Band => &entry.band,
            FormField::Mode => &entry.mode,
            FormField::Name => &entry.name,
            FormField::Qth => &entry.qth,
            FormField::Grid => &entry.grid,
            FormField::RstSent => &entry.rst_sent,
            FormField::RstRcvd => &entry.rst_rcvd,
        }
        .trim()
    }

    /// Pole puste, z raportem domyślnym albo wpisane przez program, a nie przez operatora.
    fn is_free(&self, field: FormField) -> bool {
        let value = self.form_field(field);
        let [name, qth, grid] = self.entry.filled_by_program();
        match field {
            FormField::Call | FormField::Band | FormField::Mode => value.is_empty(),
            FormField::Name => value.is_empty() || value == name,
            FormField::Qth => value.is_empty() || value == qth,
            FormField::Grid => value.is_empty() || value == grid,
            FormField::RstSent | FormField::RstRcvd => matches!(value, "" | "59" | "599"),
        }
    }

    fn set_form_field(&mut self, field: FormField, value: &str) {
        let value = value.to_string();
        match field {
            FormField::Call => {
                self.entry.callsign = value;
                self.on_callsign_changed();
            }
            FormField::Band => self.entry.band = value,
            FormField::Mode => self.entry.mode = value,
            FormField::Name => self.entry.name = value,
            FormField::Qth => self.entry.qth = value,
            FormField::Grid => {
                self.entry.grid = value;
                self.recalculate_distance_from_grid();
            }
            FormField::RstSent => self.entry.rst_sent = value,
            FormField::RstRcvd => self.entry.rst_rcvd = value,
        }
    }
}

fn tuning_of(reading: &FldigiReading) -> Tuning {
    Tuning {
        dial_hz: reading.frequency_hz.unwrap_or_default(),
        mode: (reading.mode.as_deref())
            .and_then(form_mode)
            .unwrap_or_default(),
    }
}

/// Pola, które FLDigi podał. Nieodczytanego pola tu nie ma.
fn values(reading: &FldigiReading) -> Vec<(FormField, String)> {
    let log = &reading.log;
    let band = reading
        .frequency_hz
        .and_then(crate::core::bandplan::get_band_by_freq)
        .map(|band| band.name.to_string());
    FormField::AFTER_CALL
        .into_iter()
        .filter_map(|field| {
            let value = match field {
                FormField::Call => None,
                FormField::Band => band.clone(),
                FormField::Mode => reading.mode.as_deref().and_then(form_mode),
                FormField::Name => log.name.clone(),
                FormField::Qth => log.qth.clone(),
                FormField::Grid => log.locator.clone(),
                FormField::RstSent => log.rst_sent.clone(),
                FormField::RstRcvd => log.rst_rcvd.clone(),
            };
            Some((field, value?))
        })
        .collect()
}
