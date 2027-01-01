// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Bieżące dane stacji: co dostaje nowe QSO.

use super::*;
use crate::core::ingest::IngestOutcome;
use crate::core::own_station::Station;

impl SpLogApp {
    /// Podaje potokowi zapisu znak i operatora obowiązujących w tej chwili.
    pub(crate) fn publish_station(&self) {
        let station = &self.config.station;
        self.services.ingestor.station().set(Station {
            journal_id: self.active_journal.id.clone(),
            callsign: station.callsign.clone(),
            operator: station.operator.clone(),
            on_duty: self.config.operator_on_duty.clone(),
        });
    }

    /// Zapisuje QSO tej stacji. QSO z innego programu, które przyszło w trakcie pisania nowego
    /// znaku w ustawieniach, dostaje znak sprzed zmiany, a nie jego początek.
    pub(crate) fn ingest_qso(
        &mut self,
        qso: QsoRecord,
        origin: QsoOrigin,
    ) -> Result<IngestOutcome, IngestError> {
        let by_operator = matches!(
            origin,
            QsoOrigin::Form | QsoOrigin::PaperLog | QsoOrigin::Contest
        );
        if by_operator || !self.gui.chrome.typing_station {
            self.publish_station();
        }
        // Formularz zachowuje swoje QSO sam; program cyfrowy wysyła je tylko raz.
        let from_program = matches!(
            origin,
            QsoOrigin::WsjtX | QsoOrigin::Js8Call | QsoOrigin::Fldigi
        );
        let sent = from_program.then(|| qso.clone());
        let saved = self.services.ingestor.ingest(qso, origin);
        if let (Err(IngestError::Storage(_)), Some(qso)) = (&saved, sent)
            && self.services.db.delta_hub().log_was_replaced()
        {
            self.runtime.backup.refused.push((qso, origin));
        }
        saved
    }

    /// Raz na klatkę: zmiana danych stacji dociera też do QSO z REST.
    pub(crate) fn poll_station(&mut self) {
        if !std::mem::take(&mut self.gui.chrome.typing_station) {
            self.publish_station();
            self.note_open_call();
            self.store_station();
        }
    }

    /// Pole z danymi stacji: dopóki operator w nim pisze, nowy znak jeszcze nie obowiązuje.
    pub(crate) fn note_station_field(&mut self, field: &egui::Response) {
        self.gui.chrome.typing_station |= field.has_focus();
    }
}
