// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::LogDatabase;
use super::qso_store::{fts_phrase, sanitize_search_text};
use super::schema::{ORDER_CHRONO_DESC, QSO_SQL, chrono_utc, collect_qsos, qso_from_row};
use crate::core::qso::QsoRecord;
use crate::core::text::escape_like;
use rusqlite::Result;

/// Zaawansowany filtr wyszukiwania łączności
#[derive(Debug, Clone, Default)]
pub struct AdvancedQsoFilter {
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub bands: Vec<String>,
    pub modes: Vec<String>,
    pub lotw_confirmed: Option<bool>,
    pub eqsl_confirmed: Option<bool>,
    pub qsl_rcvd: Option<bool>,
    /// Potwierdzone w QRZ.com (nie liczy się do dyplomów).
    pub qrz_confirmed: Option<bool>,
    /// Jest w logu drugiej stacji według Club Log (to nie potwierdzenie).
    pub clublog_match: Option<bool>,
    pub callsign_query: Option<String>,
    /// Fragment rejonu RDA lub powiatu, DOK albo nazwy i numeru innego programu.
    pub reference_query: Option<String>,
    pub journal_id: Option<String>,
}

impl AdvancedQsoFilter {
    /// Warunki na polach dodatkowych: nazwa pola i czy ma mieć wartość `Y`.
    #[must_use]
    pub fn marks(&self) -> Vec<(&'static str, bool)> {
        use crate::core::upload_state::{CLUBLOG_MATCH, QRZ_CONFIRMED};
        [
            (QRZ_CONFIRMED, self.qrz_confirmed),
            (CLUBLOG_MATCH, self.clublog_match),
        ]
        .into_iter()
        .filter_map(|(field, wanted)| Some((field, wanted?)))
        .collect()
    }
}

impl LogDatabase {
    /// Wyszukuje duplikaty łączności w całym logu
    /// Grupuje po znaku, paśmie i emisji (opcjonalnie również po dacie)
    pub fn find_duplicate_qsos(
        &self,
        journal_id: &str,
        match_same_day: bool,
    ) -> Result<Vec<Vec<QsoRecord>>> {
        let partition_by = if match_same_day {
            "callsign, band COLLATE NOCASE, mode COLLATE NOCASE, qso_date"
        } else {
            "callsign, band COLLATE NOCASE, mode COLLATE NOCASE"
        };

        let query_sql = format!(
            "SELECT {} FROM (
                SELECT {},
                       COUNT(*) OVER (PARTITION BY {partition_by}) AS dup_cnt
                FROM qso_records
                WHERE journal_id = ?1
            )
            WHERE dup_cnt > 1
            ORDER BY callsign ASC, band COLLATE NOCASE ASC, mode COLLATE NOCASE ASC,
                     qso_date ASC, time_on ASC, id ASC",
            QSO_SQL.select_columns, QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&query_sql)?;
        let rows = stmt.query_map(rusqlite::params![journal_id], qso_from_row)?;

        let mut groups: Vec<Vec<QsoRecord>> = Vec::new();
        let mut current_key: Option<(String, String, String, String)> = None;
        let mut current_cluster: Vec<QsoRecord> = Vec::new();

        for row in rows {
            let qso = row?;
            let key = (
                qso.callsign.clone(),
                qso.band.to_ascii_lowercase(),
                qso.mode.to_ascii_uppercase(),
                if match_same_day {
                    qso.qso_date.clone()
                } else {
                    String::new()
                },
            );
            if current_key.as_ref() == Some(&key) {
                current_cluster.push(qso);
            } else {
                if current_cluster.len() > 1 {
                    groups.push(std::mem::take(&mut current_cluster));
                } else {
                    current_cluster.clear();
                }
                current_key = Some(key);
                current_cluster.push(qso);
            }
        }
        if current_cluster.len() > 1 {
            groups.push(current_cluster);
        }

        Ok(groups)
    }

    /// Rekordy filtra do eksportu ADIF razem z polami spoza mapowania (`qso_extra`, M-01).
    pub fn search_qsos_for_export(&self, filter: &AdvancedQsoFilter) -> Result<Vec<QsoRecord>> {
        self.read_snapshot(|db| {
            let mut qsos = db.search_qsos_advanced(filter)?;
            if let Some(journal_id) = filter.journal_id.as_deref() {
                db.attach_extra_fields_for_journal(journal_id, &mut qsos)?;
            }
            Ok(qsos)
        })
    }

    /// Wyszukiwanie łączności z wieloma kryteriami (zaawansowane filtrowanie), od najnowszej.
    /// Wartości od użytkownika są wiązane parametrami; tekst ≥ 3 znaków szuka `qso_fts`
    /// (FTS5 `trigram`), krótszy — `LIKE` z escapowanymi `%`/`_`/`\` ([`advanced_conditions`]).
    pub fn search_qsos_advanced(&self, filter: &AdvancedQsoFilter) -> Result<Vec<QsoRecord>> {
        let (conditions, values) = self.filter_conditions(filter)?;
        let sql = advanced_list_sql(&conditions);
        let mut stmt = self.conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            values.iter().map(std::convert::AsRef::as_ref).collect();
        collect_qsos(&mut stmt, param_refs.as_slice())
    }

    /// Strona wyniku filtra w SQL (`v1.5.0` #7, REST API v1): `limit` wierszy od `start`
    /// w porządku `chrono_utc DESC, id DESC` (rekordy bez `chrono_utc` na końcu), bez
    /// wczytywania całego wyniku. Wiersz „limit + 1” jest tylko podglądem, czy istnieje
    /// następna strona — wtedy `next` wskazuje ostatni zwrócony wiersz.
    pub fn search_qsos_page(
        &self,
        filter: &AdvancedQsoFilter,
        start: QsoPageStart,
        limit: usize,
    ) -> Result<QsoPage> {
        let (conditions, values) = self.filter_conditions(filter)?;
        let mut rows: Vec<(QsoRecord, Option<i64>)> = Vec::new();
        match start {
            QsoPageStart::Offset(offset) => {
                let sql = page_offset_sql(&conditions, values.len());
                rows = self.page_rows(&sql, &values, &[&(limit as i64 + 1), &(offset as i64)])?;
            }
            QsoPageStart::After(cursor) => {
                if let Some(chrono) = cursor.chrono {
                    let sql = page_after_sql(&conditions, values.len());
                    rows =
                        self.page_rows(&sql, &values, &[&chrono, &cursor.id, &(limit as i64 + 1)])?;
                }
                if rows.len() <= limit {
                    // Ogon `chrono_utc IS NULL` (po wszystkich rekordach z datą).
                    let below = if cursor.chrono.is_some() {
                        i64::MAX
                    } else {
                        cursor.id
                    };
                    let wanted = (limit - rows.len()) as i64 + 1;
                    let sql = page_null_tail_sql(&conditions, values.len());
                    rows.extend(self.page_rows(&sql, &values, &[&below, &wanted])?);
                }
            }
        }
        let next = if rows.len() > limit {
            rows.truncate(limit);
            rows.last().map(|(q, chrono)| QsoCursor {
                chrono: *chrono,
                id: q.id.unwrap_or_default(),
            })
        } else {
            None
        };
        Ok(QsoPage {
            rows: rows.into_iter().map(|(q, _)| q).collect(),
            next,
        })
    }

    /// Plan `EXPLAIN QUERY PLAN` zapytań strony (diagnostyka pomiaru, `v1.5.0` #7, O10):
    /// kroki planu w kolejności zapytań (keyset — część z datą, potem ogon `NULL`).
    pub fn search_page_plan(
        &self,
        filter: &AdvancedQsoFilter,
        start: QsoPageStart,
    ) -> Result<Vec<String>> {
        let (conditions, values) = self.filter_conditions(filter)?;
        let sqls = match start {
            QsoPageStart::Offset(_) => vec![page_offset_sql(&conditions, values.len())],
            QsoPageStart::After(_) => vec![
                page_after_sql(&conditions, values.len()),
                page_null_tail_sql(&conditions, values.len()),
            ],
        };
        let mut plan = Vec::new();
        for sql in sqls {
            let mut stmt = self.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let missing = stmt.parameter_count().saturating_sub(values.len());
            let nulls = vec![rusqlite::types::Null; missing];
            let params: Vec<&dyn rusqlite::ToSql> = values
                .iter()
                .map(std::convert::AsRef::as_ref)
                .chain(nulls.iter().map(|n| n as &dyn rusqlite::ToSql))
                .collect();
            let steps = stmt.query_map(params.as_slice(), |r| r.get::<_, String>(3))?;
            for step in steps {
                plan.push(step?);
            }
        }
        Ok(plan)
    }

    fn page_rows(
        &self,
        sql: &str,
        values: &[Box<dyn rusqlite::ToSql>],
        extra: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<(QsoRecord, Option<i64>)>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let chrono_column = stmt.column_count() - 1;
        let params: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(std::convert::AsRef::as_ref)
            .chain(extra.iter().copied())
            .collect();
        let rows = stmt.query_map(params.as_slice(), |row| {
            Ok((
                qso_from_row(row)?,
                row.get::<_, Option<i64>>(chrono_column)?,
            ))
        })?;
        rows.collect()
    }
}

/// Kursor stronicowania keyset (`v1.5.0` #7, REST API v1): ostatni wiersz strony w porządku
/// `chrono_utc DESC, id DESC`; `chrono = None` — ogon rekordów bez `chrono_utc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QsoCursor {
    pub chrono: Option<i64>,
    pub id: i64,
}

/// Początek strony: przesunięcie albo pozycja po kursorze.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QsoPageStart {
    Offset(usize),
    After(QsoCursor),
}

/// Strona wyniku i kursor następnej strony (`None` = koniec wyniku).
#[derive(Debug, Clone, Default)]
pub struct QsoPage {
    pub rows: Vec<QsoRecord>,
    pub next: Option<QsoCursor>,
}

/// Najwięcej wartości jednej listy filtra (`band`, `mode`) przyjmowanych przez REST API
/// (`10B.1a`, `C-05`); więcej to `400 Bad Request`.
pub const MAX_FILTER_VALUES: usize = 32;

/// Wartości bez powtórzeń, w kolejności pierwszego wystąpienia.
fn distinct(values: &[String]) -> Vec<&String> {
    let mut seen = std::collections::HashSet::new();
    values.iter().filter(|v| seen.insert(v.as_str())).collect()
}

/// Niepełna data „do” obejmuje cały podany rok albo miesiąc: `202609` → `20260999`.
pub(crate) fn end_of_period(digits: &str) -> String {
    format!("{digits:9<8}")
}

/// Warunki filtra zaawansowanego (`AND …`) i ich parametry `?1..?n` — wspólne dla pełnej
/// listy, strony `LIMIT/OFFSET` i keyset. Tekst ≥ 3 znaków (liczonych w znakach Unicode)
/// idzie przez `qso_fts` z filtrem kolumn `{callsign name comment}` (te same kolumny co
/// `LIKE`); krótszy — `LIKE … ESCAPE '\'` (`v1.5.0` #7, O9/O10).
pub(crate) fn advanced_conditions(
    filter: &AdvancedQsoFilter,
) -> (Vec<String>, Vec<Box<dyn rusqlite::ToSql>>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

    if let Some(ref jid) = filter.journal_id {
        conditions.push(format!("journal_id = ?{}", values.len() + 1));
        values.push(Box::new(jid.clone()));
    }
    // Migracja 12: pełna data `YYYYMMDD` to zakres `chrono_utc` (indeks dziennika);
    // inne wejście zachowuje dotychczasowe porównanie tekstu `qso_date`.
    if let Some(ref from) = filter.date_from {
        let normalized_from: String = from.chars().filter(char::is_ascii_digit).collect();
        if let Some(start) = chrono_utc(&normalized_from, "000000") {
            conditions.push(format!("chrono_utc >= ?{}", values.len() + 1));
            values.push(Box::new(start));
        } else if !normalized_from.is_empty() {
            conditions.push(format!("qso_date >= ?{}", values.len() + 1));
            values.push(Box::new(normalized_from));
        }
    }
    if let Some(ref to) = filter.date_to {
        let normalized_to: String = to.chars().filter(char::is_ascii_digit).collect();
        if let Some(end) = chrono_utc(&normalized_to, "235959") {
            conditions.push(format!("chrono_utc <= ?{}", values.len() + 1));
            values.push(Box::new(end));
        } else if !normalized_to.is_empty() {
            conditions.push(format!("qso_date <= ?{}", values.len() + 1));
            values.push(Box::new(end_of_period(&normalized_to)));
        }
    }
    // `10B.1a` (`C-05`): powtórzone wartości nie mnożą parametrów ani wariantów
    // `prepare_cached` (limit liczby wartości egzekwuje REST API: `MAX_FILTER_VALUES`).
    let bands = distinct(&filter.bands);
    let modes = distinct(&filter.modes);
    if !bands.is_empty() {
        let placeholders: Vec<String> = bands
            .iter()
            .map(|b| {
                values.push(Box::new((*b).clone()));
                format!("?{}", values.len())
            })
            .collect();
        conditions.push(format!(
            "band COLLATE NOCASE IN ({})",
            placeholders.join(",")
        ));
    }
    if !modes.is_empty() {
        let placeholders: Vec<String> = modes
            .iter()
            .map(|m| {
                values.push(Box::new((*m).clone()));
                format!("?{}", values.len())
            })
            .collect();
        conditions.push(format!(
            "mode COLLATE NOCASE IN ({})",
            placeholders.join(",")
        ));
    }
    if let Some(lotw) = filter.lotw_confirmed {
        conditions.push(if lotw {
            "lotw_qsl_rcvd = 'Y'".to_string()
        } else {
            "(lotw_qsl_rcvd IS NULL OR lotw_qsl_rcvd <> 'Y')".to_string()
        });
    }
    if let Some(eqsl) = filter.eqsl_confirmed {
        conditions.push(if eqsl {
            "eqsl_qsl_rcvd = 'Y'".to_string()
        } else {
            "(eqsl_qsl_rcvd IS NULL OR eqsl_qsl_rcvd <> 'Y')".to_string()
        });
    }
    if let Some(qsl) = filter.qsl_rcvd {
        conditions.push(if qsl {
            "qsl_rcvd = 'Y'".to_string()
        } else {
            "(qsl_rcvd IS NULL OR qsl_rcvd <> 'Y')".to_string()
        });
    }
    for (field, wanted) in filter.marks() {
        conditions.push(format!(
            "id {}IN (SELECT qso_id FROM qso_extra WHERE field = '{field}' AND value = 'Y')",
            if wanted { "" } else { "NOT " }
        ));
    }
    if let Some(ref query) = filter.callsign_query {
        let text = sanitize_search_text(query);
        let text = text.as_str();
        if let Some(phrase) = fts_phrase(text) {
            values.push(Box::new(format!(
                "{{{}}} : {phrase}",
                ADVANCED_TEXT_COLUMNS.join(" ")
            )));
            conditions.push(format!("id IN ({FTS_ROWIDS_SQL} ?{})", values.len()));
        } else if !text.is_empty() {
            // Escapuje %, _ i \ (znaki specjalne LIKE) znakiem ucieczki '\', żeby wpisany
            // przez użytkownika tekst nie działał jak wzorzec wildcard.
            let like_pattern = format!("%{}%", escape_like(&text.to_uppercase()));
            let mut ors = Vec::new();
            for column in ADVANCED_TEXT_COLUMNS {
                values.push(Box::new(like_pattern.clone()));
                ors.push(format!("{column} LIKE ?{} ESCAPE '\\'", values.len()));
            }
            conditions.push(format!("({})", ors.join(" OR ")));
        }
    }
    if let Some(query) = filter.reference_query.as_deref() {
        let query = sanitize_search_text(query.trim());
        if !query.is_empty() {
            values.push(Box::new(format!("%{}%", escape_like(&query))));
            conditions.push(reference_condition(&format!("?{}", values.len())));
        }
    }
    (conditions, values)
}

impl super::LogDatabase {
    /// Warunki filtra zaawansowanego razem z rejonami RDA ze starszych zapisów.
    pub(super) fn filter_conditions(
        &self,
        filter: &AdvancedQsoFilter,
    ) -> Result<(Vec<String>, Vec<Box<dyn rusqlite::ToSql>>)> {
        let (mut conditions, mut values) = advanced_conditions(filter);
        let query = filter.reference_query.as_deref().unwrap_or_default();
        let query = sanitize_search_text(query.trim());
        if !query.is_empty()
            && let Some(reference) = conditions.last_mut()
        {
            let old = self.old_rda_ids(filter.journal_id.as_deref(), &query)?;
            if !old.is_empty() {
                values.push(Box::new(old));
                let list = format!("SELECT value FROM json_each(?{})", values.len());
                *reference = format!("({reference} OR id IN ({list}))");
            }
        }
        Ok((conditions, values))
    }

    /// Lista JSON z `id` QSO, których rejon RDA jest w komentarzu albo stanie. Ta sama reguła co
    /// w liczniku dyplomu ([`crate::core::awards::rda_of`]). Pusta, gdy nie ma żadnego.
    pub(super) fn old_rda_ids(&self, journal: Option<&str>, query: &str) -> Result<String> {
        let query = query.trim().to_uppercase();
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, dxcc, cnty, comment, state FROM qso_records \
             WHERE dxcc IN (15, 54, 61, 126, 151) AND (?1 IS NULL OR journal_id = ?1)",
        )?;
        let mut rows = stmt.query([journal])?;
        let mut found: Vec<String> = Vec::new();
        while let Some(row) = rows.next()? {
            let qso = crate::core::qso::QsoRecord {
                dxcc: row.get(1)?,
                cnty: row.get(2)?,
                comment: row.get(3)?,
                state: row.get(4)?,
                ..Default::default()
            };
            let areas = crate::core::awards::rda_of(&qso);
            if areas.iter().any(|area| area.contains(&query)) {
                found.push(row.get::<_, i64>(0)?.to_string());
            }
        }
        Ok(if found.is_empty() {
            String::new()
        } else {
            format!("[{}]", found.join(","))
        })
    }
}

/// Warunek na polach RDA lub powiatu, DOK i innego programu; `pattern` to wzorzec `LIKE`. Stare
/// zapisy RDA dodaje [`super::LogDatabase::old_rda_ids`].
pub(crate) fn reference_condition(pattern: &str) -> String {
    let like = |column: &str| format!("{column} LIKE {pattern} ESCAPE '\\'");
    format!(
        "({} OR {} OR {} OR id IN (SELECT qso_id FROM qso_extra WHERE field = '{}' AND {}))",
        like("cnty"),
        like("sig"),
        like("sig_info"),
        crate::core::special_fields::DOK_FIELD,
        like("value"),
    )
}

/// Kolumny tekstu filtra zaawansowanego (znak, imię, komentarz).
pub(crate) const ADVANCED_TEXT_COLUMNS: [&str; 3] = ["callsign", "name", "comment"];
/// Podzapytanie FTS5: `rowid` = `qso_records.id` pasujące do frazy z filtrem kolumn.
pub(crate) const FTS_ROWIDS_SQL: &str = "SELECT rowid FROM qso_fts WHERE qso_fts MATCH";

pub(super) fn where_clause(conditions: &[String]) -> String {
    let mut out = String::new();
    for c in conditions {
        out.push_str(" AND ");
        out.push_str(c);
    }
    out
}

/// `SELECT … WHERE 1=1 AND …` filtra (bez porządku).
/// Pełna lista wyniku filtra od najnowszego — jedno zapytanie dla listy i eksportu
/// strumieniowego (`10B.1b`, `B-04`), objęte regułą planu `EXPLAIN` „7B.2 … list”.
pub(crate) fn advanced_list_sql(conditions: &[String]) -> String {
    let mut sql = advanced_base_sql(conditions);
    sql.push_str(" ORDER BY ");
    sql.push_str(ORDER_CHRONO_DESC);
    sql
}

pub(crate) fn advanced_base_sql(conditions: &[String]) -> String {
    format!(
        "SELECT {} FROM qso_records WHERE 1=1{}",
        QSO_SQL.select_columns,
        where_clause(conditions)
    )
}

/// Strona `LIMIT ?a OFFSET ?b` (parametry po `bound` parametrach filtra), z `chrono_utc`.
pub(crate) fn page_offset_sql(conditions: &[String], bound: usize) -> String {
    format!(
        "SELECT {}, chrono_utc FROM qso_records WHERE 1=1{} ORDER BY {ORDER_CHRONO_DESC} LIMIT ?{} OFFSET ?{}",
        QSO_SQL.select_columns,
        where_clause(conditions),
        bound + 1,
        bound + 2
    )
}

/// Keyset, część z datą: wiersze po `(chrono_utc, id)` kursora, `LIMIT ?c`.
pub(crate) fn page_after_sql(conditions: &[String], bound: usize) -> String {
    format!(
        "SELECT {}, chrono_utc FROM qso_records WHERE 1=1{} AND chrono_utc IS NOT NULL AND (chrono_utc, id) < (?{}, ?{}) ORDER BY {ORDER_CHRONO_DESC} LIMIT ?{}",
        QSO_SQL.select_columns,
        where_clause(conditions),
        bound + 1,
        bound + 2,
        bound + 3
    )
}

/// Keyset, ogon bez daty: `chrono_utc IS NULL AND id < ?a`, malejąco po `id`, `LIMIT ?b`.
pub(crate) fn page_null_tail_sql(conditions: &[String], bound: usize) -> String {
    format!(
        "SELECT {}, chrono_utc FROM qso_records WHERE 1=1{} AND chrono_utc IS NULL AND id < ?{} ORDER BY id DESC LIMIT ?{}",
        QSO_SQL.select_columns,
        where_clause(conditions),
        bound + 1,
        bound + 2
    )
}
