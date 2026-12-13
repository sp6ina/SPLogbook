// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! TEST-ONLY wyrocznia tabeli dziennika (`v1.5.0` #10, 10B.1, O2): wierna kopia filtra,
//! drill-downu i sortowania dawnego bufora GUI `LogViewState` (pełna przebudowa
//! `ensure_sorted_indices_cached` sprzed usunięcia ścieżki awaryjnej `SPLOG_LOG_VIEW=legacy`)
//! wraz z porównaniem tekstu bez rozróżniania wielkości liter z `logbook_table.rs`.
//!
//! Wyrocznia celowo nie korzysta z `core::log_index` ani `core::text`: test różnicowy porównuje
//! niezależną implementację `Vec<QsoRecord>` z silnikiem `LogIndex`. Drill-down używa
//! produkcyjnego `DrillFilter::matches` (kod GUI, nie silnika) — jak dawny bufor.

use splogbook::core::qso::QsoRecord;
use splogbook::gui::drill_filter::DrillFilter;

/// Dziennik w porządku `ORDER_CHRONO_DESC` (od najnowszego) — jak dawny bufor tabeli.
pub struct LogViewOracle {
    rows: Vec<QsoRecord>,
}

impl LogViewOracle {
    pub fn new(rows: Vec<QsoRecord>) -> Self {
        Self { rows }
    }

    /// `id` wierszy widoku po szybkim filtrze `quick`, drill-downie i sortowaniu, w kolejności
    /// tabeli.
    pub fn sorted_ids(
        &self,
        quick: &str,
        drill: Option<&DrillFilter>,
        sort_column: u8,
        sort_asc: bool,
    ) -> Vec<i64> {
        let query = quick.trim().to_uppercase();
        let mut sorted: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, qso)| {
                drill.is_none_or(|d| d.matches(qso)) && row_matches_query(qso, &query)
            })
            .map(|(i, _)| i)
            .collect();
        sorted.sort_by(|&a, &b| {
            let (Some(qa), Some(qb)) = (self.rows.get(a), self.rows.get(b)) else {
                return a.cmp(&b);
            };
            let ord = match sort_column {
                1 => qa.callsign.cmp(&qb.callsign),
                2 => qa.band.cmp(&qb.band),
                3 => qa.mode.cmp(&qb.mode),
                4 => qa
                    .country
                    .as_deref()
                    .unwrap_or("")
                    .cmp(qb.country.as_deref().unwrap_or("")),
                _ => {
                    let da = normalize_digits_stack::<8>(&qa.qso_date);
                    let db = normalize_digits_stack::<8>(&qb.qso_date);
                    da.cmp(&db)
                        .then_with(|| {
                            let ta = normalize_digits_stack::<6>(&qa.time_on);
                            let tb = normalize_digits_stack::<6>(&qb.time_on);
                            ta.cmp(&tb)
                        })
                        .then_with(|| qa.id.cmp(&qb.id))
                }
            };
            if sort_asc { ord } else { ord.reverse() }
        });
        sorted
            .iter()
            .filter_map(|&i| self.rows.get(i).and_then(|q| q.id))
            .collect()
    }
}

/// Szybki filtr tabeli: znak, pasmo, emisja, kraj, imię, QTH, lokator albo komentarz zawiera
/// `query_upper` (już przycięte i wielkimi literami). Puste zapytanie pasuje.
fn row_matches_query(qso: &QsoRecord, query_upper: &str) -> bool {
    let has = contains_case_insensitive;
    query_upper.is_empty()
        || has(&qso.callsign, query_upper)
        || has(&qso.band, query_upper)
        || has(&qso.mode, query_upper)
        || has(qso.country.as_deref().unwrap_or(""), query_upper)
        || has(qso.name.as_deref().unwrap_or(""), query_upper)
        || has(qso.qth.as_deref().unwrap_or(""), query_upper)
        || has(qso.gridsquare.as_deref().unwrap_or(""), query_upper)
        || has(qso.comment.as_deref().unwrap_or(""), query_upper)
}

/// Zawieranie podciągu bez rozróżniania wielkości liter (ASCII bajtowo, Unicode znak po znaku
/// przez `char::to_uppercase`).
fn contains_case_insensitive(haystack: &str, needle_upper: &str) -> bool {
    if needle_upper.is_empty() {
        return true;
    }
    if haystack.len() < needle_upper.len() {
        return false;
    }
    if haystack.is_ascii() && needle_upper.is_ascii() {
        return haystack
            .as_bytes()
            .windows(needle_upper.len())
            .any(|w| w.eq_ignore_ascii_case(needle_upper.as_bytes()));
    }
    for (start, _) in haystack.char_indices() {
        let mut h_chars = haystack[start..].chars();
        let mut matched = true;
        for nc in needle_upper.chars() {
            match h_chars.next() {
                Some(hc) if hc.to_uppercase().eq(nc.to_uppercase()) => {}
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return true;
        }
    }
    false
}

/// Cyfry daty/czasu (pomija `-`, `:`, `.`, `/`) dopełnione zerami z prawej do `N` znaków.
fn normalize_digits_stack<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [b'0'; N];
    let mut idx = 0;
    for &b in s.as_bytes() {
        if b.is_ascii_digit() {
            if idx < N {
                out[idx] = b;
                idx += 1;
            } else {
                break;
            }
        }
    }
    out
}
