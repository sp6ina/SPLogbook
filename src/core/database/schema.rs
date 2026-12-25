// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::qso::QsoRecord;
use std::borrow::Cow;
use std::sync::LazyLock;

macro_rules! qso_columns {
    ($($field:ident => $column:literal),+ $(,)?) => {
        pub(super) const QSO_DATA_COLUMNS: &[&str] = &[$($column),+];
        pub(super) const QSO_DATA_COLUMN_COUNT: usize = QSO_DATA_COLUMNS.len();
        pub(super) fn bind_params(qso: &QsoRecord) -> [&dyn rusqlite::ToSql; QSO_DATA_COLUMN_COUNT] {
            [$(&qso.$field),+]
        }
        pub(super) fn qso_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QsoRecord> {
            let mut next = 0usize;
            let mut column = || { let index = next; next += 1; index };
            Ok(QsoRecord { id: Some(row.get(column())?), $($field: row.get(column())?),+, extra_fields: Vec::new() })
        }
        const _: fn(&QsoRecord) = |q| { let QsoRecord { id: _, extra_fields: _, $($field: _),+ } = q; };
    };
}

qso_columns! {
    callsign => "callsign",
    band => "band",
    mode => "mode",
    submode => "submode",
    qso_date => "qso_date",
    time_on => "time_on",
    time_off => "time_off",
    freq => "freq",
    freq_rx => "freq_rx",
    rst_sent => "rst_sent",
    rst_rcvd => "rst_rcvd",
    name => "name",
    qth => "qth",
    gridsquare => "gridsquare",
    state => "state",
    iota => "iota",
    sota_ref => "sota_ref",
    pota_ref => "pota_ref",
    pga_ref => "pga_ref",
    dxcc => "dxcc",
    country => "country",
    continent => "continent",
    cqz => "cqz",
    ituz => "ituz",
    comment => "comment",
    qsl_via => "qsl_via",
    qsl_manager => "qsl_manager",
    qsl_sent => "qsl_sent",
    qsl_rcvd => "qsl_rcvd",
    qsl_sent_date => "qsl_sent_date",
    qsl_rcvd_date => "qsl_rcvd_date",
    lotw_qsl_sent => "lotw_qsl_sent",
    lotw_qsl_rcvd => "lotw_qsl_rcvd",
    lotw_qslrdate => "lotw_qslrdate",
    // F-20R / F20-R2: ADIF `Date` — data wysłania do LoTW (UTC, YYYYMMDD).
    lotw_qslsdate => "lotw_qslsdate",
    eqsl_qsl_sent => "eqsl_qsl_sent",
    eqsl_qsl_rcvd => "eqsl_qsl_rcvd",
    eqsl_qslrdate => "eqsl_qslrdate",
    // F-20R / F20-R2: ADIF `Date` — data wysłania do eQSL.cc (UTC, YYYYMMDD).
    eqsl_qslsdate => "eqsl_qslsdate",
    clublog_upload_status => "clublog_upload_status",
    qrzcom_upload_status => "qrzcom_upload_status",
    sat_name => "sat_name",
    sat_mode => "sat_mode",
    prop_mode => "prop_mode",
    srx => "srx",
    stx => "stx",
    srx_string => "srx_string",
    stx_string => "stx_string",
    my_gridsquare => "my_gridsquare",
    my_state => "my_state",
    my_pota_ref => "my_pota_ref",
    my_sota_ref => "my_sota_ref",
    vucc_grids => "vucc_grids",
    audio_file => "audio_file",
    journal_id => "journal_id",
    tx_pwr => "tx_pwr",
    operator => "operator",
    station_callsign => "station_callsign",
    contest_id => "contest_id",
    my_rig => "my_rig",
    my_antenna => "my_antenna",
    cnty => "cnty",
    sig => "sig",
    sig_info => "sig_info",
    my_sig => "my_sig",
    my_sig_info => "my_sig_info",
    wwff_ref => "wwff_ref",
    my_wwff_ref => "my_wwff_ref",
    email => "email",
    tx_id => "tx_id",
}

pub(super) struct QsoSql {
    pub select_columns: String,
    pub insert: String,
    pub insert_with_id: String,
    pub update: String,
    pub update_scoped: String,
}

impl QsoSql {
    fn new() -> Self {
        let columns_joined = QSO_DATA_COLUMNS.join(", ");
        let select_columns = format!("id, {columns_joined}");
        let placeholders = (1..=QSO_DATA_COLUMN_COUNT)
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        // Migracja 12 (O2): `chrono_utc` liczony w SQL z tych samych parametrów daty i czasu.
        let chrono = chrono_utc_sql(&param_of("qso_date"), &param_of("time_on"));
        let insert = format!(
            "INSERT INTO qso_records ({columns_joined}, identity_key, chrono_utc) VALUES ({placeholders}, ?{}, {chrono})",
            QSO_DATA_COLUMN_COUNT + 1
        );
        let insert_with_id = format!(
            "INSERT INTO qso_records ({columns_joined}, id, identity_key, chrono_utc) VALUES ({placeholders}, ?{}, ?{}, {chrono})",
            QSO_DATA_COLUMN_COUNT + 1,
            QSO_DATA_COLUMN_COUNT + 2
        );
        let update_set = QSO_DATA_COLUMNS
            .iter()
            .enumerate()
            .map(|(i, col)| format!("{col} = ?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let update = format!(
            "UPDATE qso_records SET {update_set}, identity_key = ?{}, chrono_utc = {chrono} WHERE id = ?{}",
            QSO_DATA_COLUMN_COUNT + 1,
            QSO_DATA_COLUMN_COUNT + 2
        );
        let update_scoped = format!(
            "UPDATE qso_records SET {update_set}, identity_key = ?{}, chrono_utc = {chrono} WHERE id = ?{} AND journal_id = ?{}",
            QSO_DATA_COLUMN_COUNT + 1,
            QSO_DATA_COLUMN_COUNT + 2,
            QSO_DATA_COLUMN_COUNT + 3
        );
        Self {
            select_columns,
            insert,
            insert_with_id,
            update,
            update_scoped,
        }
    }
}

pub(super) static QSO_SQL: LazyLock<QsoSql> = LazyLock::new(QsoSql::new);

/// Parametr `?N` kolumny danych w `QSO_DATA_COLUMNS`.
fn param_of(column: &str) -> String {
    let index = QSO_DATA_COLUMNS
        .iter()
        .position(|c| *c == column)
        .unwrap_or_else(|| panic!("unknown QSO column {column}"));
    format!("?{}", index + 1)
}

/// `chrono_utc` (Migracja 12, O1/O2): sekundy UTC od epoki Unix z `qso_date` i `time_on`
/// albo `NULL`, gdy data nie jest prawdziwym dniem `YYYYMMDD` (po usunięciu `-`) lub czas nie
/// jest poprawnym `HHMM`/`HHMMSS` (po usunięciu `:`). Jedyne źródło reguły w SQL: zapisy
/// (`QSO_SQL`) i wypełnienie w migracji 12 używają tego wyrażenia; [`chrono_utc`] w Ruście
/// odpowiada mu 1:1 (test różnicowy). `date()` normalizuje np. 30 lutego do 2 marca, więc
/// wynik jest porównywany z wejściem.
#[must_use]
pub fn chrono_utc_sql(date: &str, time: &str) -> String {
    format!(
        "(SELECT CASE WHEN length(d) = 8 AND d NOT GLOB '*[^0-9]*' \
         AND date(substr(d, 1, 4) || '-' || substr(d, 5, 2) || '-' || substr(d, 7, 2)) \
             = substr(d, 1, 4) || '-' || substr(d, 5, 2) || '-' || substr(d, 7, 2) \
         AND length(t) IN (4, 6) AND t NOT GLOB '*[^0-9]*' \
         AND CAST(substr(t, 1, 2) AS INTEGER) < 24 AND CAST(substr(t, 3, 2) AS INTEGER) < 60 \
         AND (length(t) = 4 OR CAST(substr(t, 5, 2) AS INTEGER) < 60) \
         THEN unixepoch(substr(d, 1, 4) || '-' || substr(d, 5, 2) || '-' || substr(d, 7, 2) \
             || ' ' || substr(t, 1, 2) || ':' || substr(t, 3, 2) || ':' \
             || CASE WHEN length(t) = 6 THEN substr(t, 5, 2) ELSE '00' END) END \
         FROM (SELECT REPLACE({date}, '-', '') AS d, REPLACE({time}, ':', '') AS t))"
    )
}

/// Lustrzane odbicie [`chrono_utc_sql`] w Ruście (sortowanie w pamięci, `chrono_key`).
#[must_use]
pub fn chrono_utc(qso_date: &str, time_on: &str) -> Option<i64> {
    let d = qso_date.replace('-', "");
    let t = time_on.replace(':', "");
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if d.len() != 8 || !digits(&d) || !(t.len() == 4 || t.len() == 6) || !digits(&t) {
        return None;
    }
    let num = |s: &str| s.parse::<i16>().ok();
    let date = jiff::civil::Date::new(
        num(&d[0..4])?,
        i8::try_from(num(&d[4..6])?).ok()?,
        i8::try_from(num(&d[6..8])?).ok()?,
    )
    .ok()?;
    let hour = num(&t[0..2])?;
    let minute = num(&t[2..4])?;
    let second = if t.len() == 6 { num(&t[4..6])? } else { 0 };
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    // Sekundy liczone arytmetycznie (dni od 1970-01-01), jak `unixepoch` w SQLite — także
    // na krańcach zakresu, gdzie `jiff::Timestamp` kończy się przed 9999-12-31.
    let epoch = jiff::civil::date(1970, 1, 1);
    let days = i64::from(date.since((jiff::Unit::Day, epoch)).ok()?.get_days());
    Some(days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))
}

pub(super) fn for_storage(qso: &QsoRecord) -> Cow<'_, QsoRecord> {
    let call_upper = qso.callsign.to_uppercase();
    let mode_upper = qso.mode.to_uppercase();
    let call_matches = qso.callsign == call_upper;
    let mode_matches = qso.mode == mode_upper;
    let journal_matches = qso.journal_id.is_some();

    if call_matches && mode_matches && journal_matches {
        Cow::Borrowed(qso)
    } else {
        let mut owned = qso.clone();
        if !call_matches {
            owned.callsign = call_upper;
        }
        if !mode_matches {
            owned.mode = mode_upper;
        }
        if !journal_matches {
            owned.journal_id = Some("DEFAULT".to_string());
        }
        Cow::Owned(owned)
    }
}

/// Porządek chronologiczny (Migracja 12, O3): `chrono_utc`, a przy równym czasie `id`.
/// `NULL` (zła data/czas) jest najmniejszy: na początku `ASC`, na końcu `DESC`. Indeksy
/// `(journal_id, chrono_utc, id)` i `(journal_id, callsign, chrono_utc, id)` obsługują go
/// bez sortowania w pamięci (strażnik `EXPLAIN QUERY PLAN`).
pub(super) const ORDER_CHRONO_DESC: &str = "chrono_utc DESC, id DESC";
pub(super) const ORDER_CHRONO_ASC: &str = "chrono_utc ASC, id ASC";

/// Klucz sortowania w pamięci zgodny z `ORDER_CHRONO_ASC` (`None` < `Some`, jak `NULL` w SQLite).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChronoKey {
    chrono_utc: Option<i64>,
    id: i64,
}

#[must_use]
pub fn chrono_key(qso: &QsoRecord) -> ChronoKey {
    ChronoKey {
        chrono_utc: chrono_utc(&qso.qso_date, &qso.time_on),
        id: qso.id.unwrap_or(0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QslChannel {
    Lotw,
    Eqsl,
    Qrz,
    ClubLog,
    /// Karta papierowa.
    Paper,
}

/// Gdzie przy QSO jest potwierdzenie serwisu. Nazwy są stałe, nigdy z zewnątrz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfirmPlace {
    /// Kolumny `qso_records`: stan i data.
    Columns(&'static str, &'static str),
    /// Kolumny, które prowadzi operator: `V` (sprawdzone) i `I` (bez karty) to też decyzja.
    Operator(&'static str, &'static str),
    /// Pola `qso_extra` o nazwach z ADIF: stan i data.
    Extra(&'static str, &'static str),
    /// Samo pole `qso_extra` ze stanem: serwis nie podaje daty.
    Flag(&'static str),
}

impl QslChannel {
    pub(super) const fn place(self) -> ConfirmPlace {
        match self {
            Self::Lotw => ConfirmPlace::Columns("lotw_qsl_rcvd", "lotw_qslrdate"),
            Self::Eqsl => ConfirmPlace::Columns("eqsl_qsl_rcvd", "eqsl_qslrdate"),
            Self::Qrz => ConfirmPlace::Extra(
                crate::core::upload_state::QRZ_CONFIRMED,
                crate::core::upload_state::QRZ_CONFIRMED_DATE,
            ),
            Self::Paper => ConfirmPlace::Operator("qsl_rcvd", "qsl_rcvd_date"),
            Self::ClubLog => ConfirmPlace::Flag(crate::core::upload_state::CLUBLOG_MATCH),
        }
    }
}

/// Zapis pola `qso_extra`; `when` mówi, kiedy jest co zapisać.
fn extra_write(field: &str, value: &str, when: &str) -> String {
    format!(
        "INSERT INTO qso_extra (qso_id, field, value) \
         SELECT id, '{field}', {value} FROM qso_records \
         WHERE id = ?2 AND journal_id = ?3 AND {when} \
         ON CONFLICT (qso_id, field) DO UPDATE SET value = excluded.value \
         WHERE qso_extra.value IS NOT excluded.value"
    )
}

impl ConfirmPlace {
    /// Wyrażenie SQL „QSO `qso_records` jest potwierdzone”.
    pub(super) fn confirmed_sql(self) -> String {
        match self {
            Self::Columns(status, _) => format!("qso_records.{status} IS 'Y'"),
            Self::Operator(status, _) => {
                format!("COALESCE(qso_records.{status}, '') IN ('Y', 'V', 'I')")
            }
            Self::Extra(status, _) | Self::Flag(status) => format!(
                "EXISTS (SELECT 1 FROM qso_extra e WHERE e.qso_id = qso_records.id \
                 AND e.field = '{status}' AND e.value = 'Y')"
            ),
        }
    }

    /// Zapisy potwierdzenia: `?1` data albo `NULL`, `?2` QSO, `?3` dziennik. Każdy zmienia
    /// wiersz tylko wtedy, gdy jest w nim coś innego.
    pub(super) fn write_sql(self) -> Vec<String> {
        match self {
            Self::Operator(status, date) => vec![format!(
                "UPDATE qso_records
                 SET {status} = 'Y', {date} = COALESCE(NULLIF({date}, ''), ?1)
                 WHERE id = ?2 AND journal_id = ?3
                   AND COALESCE({status}, '') NOT IN ('Y', 'V', 'I')"
            )],
            Self::Columns(status, date) => vec![format!(
                "UPDATE qso_records
                 SET {status} = 'Y', {date} = COALESCE(?1, {date})
                 WHERE id = ?2 AND journal_id = ?3
                   AND ({status} IS NOT 'Y' OR (?1 IS NOT NULL AND {date} IS NOT ?1))"
            )],
            Self::Extra(status, date) => vec![
                extra_write(status, "'Y'", "(?1 IS NULL OR 1)"),
                extra_write(date, "?1", "?1 IS NOT NULL"),
            ],
            Self::Flag(status) => vec![extra_write(status, "'Y'", "(?1 IS NULL OR 1)")],
        }
    }
}

pub(super) fn collect_qsos<P: rusqlite::Params>(
    stmt: &mut rusqlite::Statement<'_>,
    params: P,
) -> rusqlite::Result<Vec<QsoRecord>> {
    let rows = stmt.query_map(params, qso_from_row)?;
    rows.collect()
}
