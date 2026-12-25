// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zgłaszanie do PSK Reporter QSO zapisanych ręcznie (`v1.6.0` #3, `3A`).

use super::SpLogApp;
use crate::cloud::psk_reporter::{
    MAX_QUEUE, PskSender, SendWanted, Station, Targets, report_of, reporting_station,
};
use crate::core::database::QsoDelta;
use crate::core::ingest::QsoOrigin;
use crate::core::qso::QsoRecord;
use std::sync::Arc;

impl SpLogApp {
    /// Stacja zgłaszająca z ustawień; `None` = brakuje znaku albo lokatora.
    pub(crate) fn psk_station(&self) -> Option<Station> {
        let station = &self.config.station;
        let fine = self.config.data_sources.psk_send.fine_locator;
        reporting_station(&station.callsign, &station.gridsquare, fine)
    }

    /// Faza zdarzeń w tle: przekazuje zadaniu ustawienia i zgłoszenia.
    pub(crate) fn poll_psk_sending(&mut self) {
        let rules = &self.config.data_sources.psk_send;
        let enabled = rules.enabled;
        let outbox = &mut self.hearing.sending.outbox;
        outbox.retain(|report| report.is_allowed(rules));
        if enabled && self.hearing.sending.sender.is_none() {
            self.start_psk_sender();
        }
        let wanted = SendWanted {
            rules: self.config.data_sources.psk_send.clone(),
            station: self.psk_station(),
        };
        let sending = &mut self.hearing.sending;
        if let Some(sender) = &sending.sender {
            sender.set(&wanted);
            for report in sending.outbox.drain(..) {
                sender.report(report);
            }
        }
    }

    fn start_psk_sender(&mut self) {
        // Bez katalogu danych nie ma gdzie zapisać czasu wysyłki, więc nic nie wychodzi.
        if self.feeds.is_online() {
            self.hearing.sending.sender = Some(PskSender::spawn(
                Arc::clone(&self.feeds.gate),
                Arc::clone(&self.feeds.clock),
                Targets::default(),
                SendWanted::default(),
                self.repaint_waker(),
            ));
        }
    }

    /// Pakiet próbny na port testowy serwisu, po kliknięciu.
    pub(crate) fn send_psk_test(&mut self) {
        if self.hearing.sending.sender.is_none() {
            self.start_psk_sender();
        }
        if let (Some(sender), Some(station)) = (&self.hearing.sending.sender, self.psk_station()) {
            sender.send_test(station);
        }
    }

    /// Skutek uboczny zapisu z formularza albo okna zawodów; inne drogi zapisu tu nie trafiają
    /// (`QsoOrigin::policy`).
    pub(crate) fn report_qso_to_psk(&mut self, qso: &QsoRecord, origin: QsoOrigin) {
        // Okno zawodów nie ma pola lokatora: nie wiadomo, czy operator go wpisał.
        let typed = (origin == QsoOrigin::Form)
            .then(|| self.entry.typed_locator())
            .flatten();
        let made = report_of(
            qso,
            typed,
            self.psk_station(),
            &self.config.data_sources.psk_send,
            self.feeds.clock.now().unix,
        );
        let sending = &mut self.hearing.sending;
        if self.config.data_sources.psk_send.enabled
            && sending.outbox.len() < MAX_QUEUE
            && let Ok(report) = &made
        {
            sending.outbox.push(report.clone());
        }
        sending.last = Some((qso.callsign.clone(), made));
    }

    /// QSO poprawione albo usunięte, zanim pakiet wyszedł, nie jest zgłaszane.
    pub(crate) fn withdraw_psk_reports(&mut self, delta: &QsoDelta) {
        if !self.config.data_sources.psk_send.enabled {
            return;
        }
        for change in delta.changes() {
            let (Some(id), Some(before)) = (change.id(), change.before()) else {
                continue;
            };
            let same = change.after().is_some_and(|after| {
                after.callsign == before.callsign
                    && after.band == before.band
                    && after.freq == before.freq
                    && after.mode == before.mode
                    && after.submode == before.submode
                    && after.gridsquare == before.gridsquare
                    && (&after.qso_date, &after.time_on) == (&before.qso_date, &before.time_on)
            });
            if !same {
                let sending = &mut self.hearing.sending;
                sending.outbox.retain(|report| report.qso_id != Some(id));
                if let Some(sender) = &sending.sender {
                    sender.withdraw(id);
                }
            }
        }
    }
}
