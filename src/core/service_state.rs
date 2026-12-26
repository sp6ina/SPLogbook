// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zwięzły stan QSO w serwisach (`v1.6.0` #4, `4B`): litera serwisu i znaki. Czyste funkcje dla
//! tabeli dziennika, szczegółów QSO i czytnika ekranu.

use crate::core::qso::QsoRecord;
use crate::core::upload_plan::UploadTarget;
use crate::core::upload_state::{
    CLUBLOG_MATCH, QRZ_CONFIRMED, changed_after_upload, extra, upload_status,
};

/// Co serwis wie o drugiej stacji.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Received {
    #[default]
    Nothing,
    Confirmed,
    /// QSO jest w logu drugiej stacji. To nie jest potwierdzenie.
    OtherLog,
}

/// Skąd jest wiersz stanu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Service(UploadTarget),
    Paper,
}

impl Place {
    /// Litera w kolumnie „QSL”.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Service(UploadTarget::Lotw) => 'L',
            Self::Service(UploadTarget::Eqsl) => 'E',
            Self::Paper => 'Q',
            Self::Service(UploadTarget::ClubLog) => 'C',
            Self::Service(UploadTarget::Qrz) => 'Z',
            Self::Service(UploadTarget::HamQth) => 'H',
            Self::Service(UploadTarget::HrdLog) => 'R',
            Self::Service(UploadTarget::Cloudlog) => 'W',
        }
    }

    /// Pełna nazwa; karta papierowa to „QSL” we wszystkich językach.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Service(target) => target.label(),
            Self::Paper => "QSL",
        }
    }
}

/// Stan QSO w jednym miejscu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceState {
    pub place: Place,
    pub sent: bool,
    pub changed: bool,
    pub received: Received,
}

impl ServiceState {
    const fn is_known(self) -> bool {
        self.sent || !matches!(self.received, Received::Nothing)
    }

    /// Litera i znaki: `✔` potwierdzone, `≈` w logu drugiej stacji, `⬆` wysłane, `!` zmienione
    /// po wysłaniu.
    fn push_to(self, text: &mut String) {
        text.push(self.place.letter());
        text.push(match self.received {
            Received::Confirmed => '✔',
            Received::OtherLog => '≈',
            Received::Nothing => '⬆',
        });
        if self.changed {
            text.push('!');
        }
    }
}

fn confirmed(status: &str) -> Received {
    if matches!(status.trim(), "Y" | "V") {
        Received::Confirmed
    } else {
        Received::Nothing
    }
}

/// Miejsca, w których o QSO coś wiadomo, zawsze w tej samej kolejności.
#[must_use]
pub fn service_states(qso: &QsoRecord) -> Vec<ServiceState> {
    let service = |target: UploadTarget| {
        let received = match target {
            UploadTarget::Lotw => confirmed(&qso.lotw_qsl_rcvd),
            UploadTarget::Eqsl => confirmed(&qso.eqsl_qsl_rcvd),
            UploadTarget::Qrz => confirmed(extra(qso, QRZ_CONFIRMED).unwrap_or_default()),
            UploadTarget::ClubLog if extra(qso, CLUBLOG_MATCH) == Some("Y") => Received::OtherLog,
            _ => Received::Nothing,
        };
        let changed = changed_after_upload(qso, target);
        ServiceState {
            place: Place::Service(target),
            sent: changed || upload_status(qso, target) == Some("Y"),
            changed,
            received,
        }
    };
    let paper = ServiceState {
        place: Place::Paper,
        sent: qso.qsl_sent.trim() == "Y",
        changed: false,
        received: confirmed(&qso.qsl_rcvd),
    };
    [
        service(UploadTarget::Lotw),
        service(UploadTarget::Eqsl),
        paper,
        service(UploadTarget::ClubLog),
        service(UploadTarget::Qrz),
        service(UploadTarget::HamQth),
        service(UploadTarget::HrdLog),
        service(UploadTarget::Cloudlog),
    ]
    .into_iter()
    .filter(|state| state.is_known())
    .collect()
}

/// Tekst kolumny „QSL”, na przykład `L✔ E⬆ C≈ Z⬆!`; `-`, gdy nic nie wiadomo.
#[must_use]
pub fn compact(states: &[ServiceState]) -> String {
    if states.is_empty() {
        return "-".to_string();
    }
    let mut text = String::with_capacity(states.len() * 6);
    for state in states {
        if !text.is_empty() {
            text.push(' ');
        }
        state.push_to(&mut text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::upload_state::sent_field;

    #[test]
    fn v160_4b_every_state_reads_without_colour() {
        let mut qso = QsoRecord::new("K1AA", "20m", "CW");
        assert_eq!(compact(&service_states(&qso)), "-");
        qso.lotw_qsl_sent = "Y".into();
        qso.lotw_qsl_rcvd = "Y".into();
        qso.eqsl_qsl_sent = "Y".into();
        qso.qsl_rcvd = "Y".into();
        qso.clublog_upload_status = Some("Y".into());
        qso.qrzcom_upload_status = Some("M".into());
        let hamqth = sent_field(UploadTarget::HamQth).status_extra;
        for (field, value) in [(CLUBLOG_MATCH, "Y"), (hamqth, "N")] {
            qso.extra_fields.push((field.into(), value.into()));
        }
        let states = service_states(&qso);
        assert_eq!(compact(&states), "L✔ E⬆ Q✔ C≈ Z⬆!");
        assert!(states[0].sent && states[3].sent);
        // Trafienie w Club Log nigdy nie wygląda jak potwierdzenie.
        assert_eq!(states[3].received, Received::OtherLog);
        // Zmiana po wysłaniu do LoTW ma osobne pole.
        let changed = sent_field(UploadTarget::Lotw).changed_extra.unwrap();
        qso.extra_fields.push((changed.into(), "Y".into()));
        assert!(compact(&service_states(&qso)).starts_with("L✔! "));
        // Potwierdzenie z QRZ jest widoczne także bez wysyłki stąd.
        let mut qrz = QsoRecord::new("K1AA", "20m", "CW");
        qrz.extra_fields.push((QRZ_CONFIRMED.into(), "Y".into()));
        assert_eq!(compact(&service_states(&qrz)), "Z✔");
    }

    #[test]
    fn v160_4b_every_place_has_its_own_letter() {
        let services = UploadTarget::ALL.map(Place::Service).into_iter();
        let letters: std::collections::HashSet<char> =
            services.chain([Place::Paper]).map(Place::letter).collect();
        assert_eq!(letters.len(), UploadTarget::ALL.len() + 1);
    }
}
