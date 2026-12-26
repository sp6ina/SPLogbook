// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Znacznik wysłania przy QSO, osobno dla każdego serwisu (`v1.6.0` #4, `4B`).
//!
//! LoTW i eQSL mają pola `*_QSL_SENT`. Club Log i QRZ mają własne kolumny ze stanem, a datę w
//! polach dodatkowych. HamQTH i HRDLog mają nazwy w ADIF 3.1.8, Wavelog i Cloudlog nie, więc
//! dostają nazwę `APP_SPLOGBOOK_…`. Wartości stanu (ADIF „QSO Upload Status”): `Y` wysłane, `M`
//! zmienione po wysłaniu, `N` nie wysyłać.

use crate::core::qso::QsoRecord;
use crate::core::qso_change::{EXTRA_PREFIX, is_confirmation_field};
use crate::core::upload_plan::UploadTarget;

/// Potwierdzenie z QRZ.com (ADIF 3.1.8, `Y`). Nie jest potwierdzeniem do dyplomów.
pub const QRZ_CONFIRMED: &str = "QRZCOM_QSO_DOWNLOAD_STATUS";
pub const QRZ_CONFIRMED_DATE: &str = "QRZCOM_QSO_DOWNLOAD_DATE";

/// Trafienie w Club Log (`Y`): QSO jest w logu drugiej stacji. ADIF nie ma na to nazwy, a
/// potwierdzeniem to nie jest.
pub const CLUBLOG_MATCH: &str = "APP_SPLOGBOOK_CLUBLOG_MATCH";

/// Gdzie jest znacznik serwisu. Nazwy kolumn i pól są stałe, nigdy z zewnątrz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SentField {
    pub status_column: Option<&'static str>,
    pub status_extra: &'static str,
    pub date_column: Option<&'static str>,
    pub date_extra: &'static str,
    /// Serwis nie przyjmuje poprawek, więc zmiana po wysłaniu jest tylko informacją w tym polu.
    pub changed_extra: Option<&'static str>,
}

/// Miejsce znacznika serwisu.
#[must_use]
pub const fn sent_field(target: UploadTarget) -> SentField {
    match target {
        UploadTarget::Lotw => SentField {
            status_column: Some("lotw_qsl_sent"),
            status_extra: "LOTW_QSL_SENT",
            date_column: Some("lotw_qslsdate"),
            date_extra: "LOTW_QSLSDATE",
            changed_extra: Some("APP_SPLOGBOOK_LOTW_CHANGED"),
        },
        UploadTarget::Eqsl => SentField {
            status_column: Some("eqsl_qsl_sent"),
            status_extra: "EQSL_QSL_SENT",
            date_column: Some("eqsl_qslsdate"),
            date_extra: "EQSL_QSLSDATE",
            changed_extra: Some("APP_SPLOGBOOK_EQSL_CHANGED"),
        },
        UploadTarget::ClubLog => SentField {
            status_column: Some("clublog_upload_status"),
            status_extra: "CLUBLOG_QSO_UPLOAD_STATUS",
            date_column: None,
            date_extra: "CLUBLOG_QSO_UPLOAD_DATE",
            changed_extra: None,
        },
        UploadTarget::Qrz => SentField {
            status_column: Some("qrzcom_upload_status"),
            status_extra: "QRZCOM_QSO_UPLOAD_STATUS",
            date_column: None,
            date_extra: "QRZCOM_QSO_UPLOAD_DATE",
            changed_extra: None,
        },
        UploadTarget::HamQth => SentField {
            status_column: None,
            status_extra: "HAMQTH_QSO_UPLOAD_STATUS",
            date_column: None,
            date_extra: "HAMQTH_QSO_UPLOAD_DATE",
            changed_extra: None,
        },
        UploadTarget::HrdLog => SentField {
            status_column: None,
            status_extra: "HRDLOG_QSO_UPLOAD_STATUS",
            date_column: None,
            date_extra: "HRDLOG_QSO_UPLOAD_DATE",
            changed_extra: None,
        },
        UploadTarget::Cloudlog => SentField {
            status_column: None,
            status_extra: "APP_SPLOGBOOK_CLOUDLOG_UPLOAD_STATUS",
            date_column: None,
            date_extra: "APP_SPLOGBOOK_CLOUDLOG_UPLOAD_DATE",
            changed_extra: None,
        },
    }
}

impl SentField {
    /// Wyrażenie SQL ze stanem QSO z `qso_records`. Dziennik sprzed tej wersji mógł dostać stan
    /// Club Log i QRZ z importu ADIF jako pole dodatkowe, więc jest ono czytane, gdy kolumna jest
    /// pusta.
    #[must_use]
    pub fn status_sql(&self) -> String {
        let extra = format!(
            "(SELECT value FROM qso_extra WHERE qso_id = qso_records.id AND field = '{}')",
            self.status_extra
        );
        self.status_column.map_or_else(
            || format!("COALESCE({extra}, '')"),
            |column| format!("COALESCE(NULLIF({column}, ''), {extra}, '')"),
        )
    }
}

/// Wartość pola dodatkowego; `None`, gdy go nie ma albo jest puste.
#[must_use]
pub fn extra<'a>(qso: &'a QsoRecord, name: &str) -> Option<&'a str> {
    qso.extra_fields
        .iter()
        .find(|(field, _)| field.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

/// Stan wysyłki QSO do serwisu (`Y`, `M`, `N`, dla LoTW i eQSL także `R`, `Q`, `I`).
#[must_use]
pub fn upload_status(qso: &QsoRecord, target: UploadTarget) -> Option<&str> {
    let column = match target {
        UploadTarget::Lotw => Some(qso.lotw_qsl_sent.as_str()),
        UploadTarget::Eqsl => Some(qso.eqsl_qsl_sent.as_str()),
        UploadTarget::ClubLog => qso.clublog_upload_status.as_deref(),
        UploadTarget::Qrz => qso.qrzcom_upload_status.as_deref(),
        UploadTarget::HamQth | UploadTarget::HrdLog | UploadTarget::Cloudlog => None,
    };
    column
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| extra(qso, sent_field(target).status_extra))
}

/// Stan, który znaczy „nie wysyłać”. W LoTW i eQSL jest to `I`: tam `N` jest wartością domyślną i
/// znaczy „jeszcze nie wysłane”. Wybór QSO w `database::upload_selection` ma tę samą zasadę w SQL;
/// zgodności pilnuje test `v160_4b1_the_ban_is_one_rule_for_every_path`.
#[must_use]
pub const fn ban_status(target: UploadTarget) -> &'static str {
    match target {
        UploadTarget::Lotw | UploadTarget::Eqsl => "I",
        UploadTarget::ClubLog
        | UploadTarget::Qrz
        | UploadTarget::HamQth
        | UploadTarget::HrdLog
        | UploadTarget::Cloudlog => "N",
    }
}

/// Czy operator zakazał wysyłania tego QSO do serwisu.
#[must_use]
pub fn must_not_send(qso: &QsoRecord, target: UploadTarget) -> bool {
    upload_status(qso, target) == Some(ban_status(target))
}

/// Czy wysłane QSO zmieniono później w dzienniku.
#[must_use]
pub fn changed_after_upload(qso: &QsoRecord, target: UploadTarget) -> bool {
    match sent_field(target).changed_extra {
        Some(changed) => {
            upload_status(qso, target) == Some("Y") && extra(qso, changed) == Some("Y")
        }
        None => upload_status(qso, target) == Some("M"),
    }
}

/// Pola, których zmiana nie zmienia QSO w serwisie: wyliczane ze znaku i lokalne.
const LOCAL_FIELDS: [&str; 6] = ["dxcc", "country", "continent", "cqz", "ituz", "audio_file"];

/// Czy zmieniła się treść QSO, a nie samo potwierdzenie albo znacznik wysłania.
#[must_use]
pub fn content_changed(before: &QsoRecord, after: &QsoRecord) -> bool {
    crate::core::qso_change::diff(before, after)
        .iter()
        .map(|change| change.field.trim_start_matches(EXTRA_PREFIX))
        .any(|field| !is_confirmation_field(field) && !LOCAL_FIELDS.contains(&field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_4b_every_service_has_its_own_place_for_the_sent_state() {
        let mut names = std::collections::HashSet::new();
        for target in UploadTarget::ALL {
            let field = sent_field(target);
            assert!(names.insert(field.status_extra), "{target:?}");
            assert!(names.insert(field.date_extra), "{target:?}");
            let mut qso = QsoRecord::new("SP6AAA", "20m", "CW");
            assert_ne!(upload_status(&qso, target), Some("Y"));
            match target {
                UploadTarget::Lotw => qso.lotw_qsl_sent = "Y".into(),
                UploadTarget::Eqsl => qso.eqsl_qsl_sent = "Y".into(),
                UploadTarget::ClubLog => qso.clublog_upload_status = Some("Y".into()),
                UploadTarget::Qrz => qso.qrzcom_upload_status = Some("Y".into()),
                _ => qso
                    .extra_fields
                    .push((field.status_extra.to_string(), "Y".into())),
            }
            let sent: Vec<_> = UploadTarget::ALL
                .into_iter()
                .filter(|other| upload_status(&qso, *other) == Some("Y"))
                .collect();
            assert_eq!(sent, [target]);
            assert!(!changed_after_upload(&qso, target));
        }
    }

    #[test]
    fn v160_4b_a_confirmation_is_not_a_change_of_the_qso() {
        let before = QsoRecord::new("SP6AAA", "20m", "CW");
        let mut confirmed = before.clone();
        confirmed.lotw_qsl_rcvd = "Y".into();
        confirmed.qsl_sent = "Y".into();
        confirmed.clublog_upload_status = Some("Y".into());
        confirmed.dxcc = Some(269);
        for name in [
            "HAMQTH_QSO_UPLOAD_STATUS",
            "QRZCOM_QSO_DOWNLOAD_DATE",
            "APP_SPLOGBOOK_CLOUDLOG_UPLOAD_STATUS",
            CLUBLOG_MATCH,
        ] {
            confirmed.extra_fields.push((name.into(), "Y".into()));
        }
        assert!(!content_changed(&before, &confirmed));
        let mut edited = confirmed.clone();
        edited.time_on = "0101".into();
        assert!(content_changed(&confirmed, &edited));
        let mut noted = confirmed.clone();
        noted.extra_fields.push(("DARC_DOK".into(), "X01".into()));
        assert!(content_changed(&confirmed, &noted));
    }

    /// Stan wysyłki wędruje w pliku ADIF pod nazwami z ADIF 3.1.8, każdy raz.
    #[test]
    fn v160_4b_upload_state_survives_an_adif_file() {
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.qso_date = "20261225".into();
        qso.time_on = "120000".into();
        qso.clublog_upload_status = Some("Y".into());
        qso.qrzcom_upload_status = Some("M".into());
        for target in [
            UploadTarget::HamQth,
            UploadTarget::HrdLog,
            UploadTarget::Cloudlog,
        ] {
            let field = sent_field(target).status_extra.to_string();
            qso.extra_fields.push((field, "Y".into()));
        }
        let text = crate::core::adif::export_adif(std::slice::from_ref(&qso), "", "");
        assert_eq!(text.matches("CLUBLOG_QSO_UPLOAD_STATUS").count(), 1);
        let read = crate::core::adif::parse_adif(&text).remove(0);
        for target in UploadTarget::ALL {
            assert_eq!(upload_status(&read, target), upload_status(&qso, target));
        }
        assert_eq!(read.clublog_upload_status.as_deref(), Some("Y"));
        assert!(changed_after_upload(&read, UploadTarget::Qrz));
        assert_eq!(read.extra_fields.len(), 3);
    }
}
