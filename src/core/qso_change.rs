// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Różnice między dwiema wersjami QSO, pole po polu (`v1.6.0` #2, `2B`).
//!
//! Edycja, cofnięcie i zmiana zbiorcza zapisują tylko pola, które naprawdę zmieniły: potwierdzenie
//! albo oznaczenie wysyłki, które przyszło w międzyczasie, zostaje. Funkcje są czyste: bez bazy,
//! zegara i GUI. Nazwą pola jest nazwa kolumny, a pola dodatkowego (`qso_extra`) — `+NAZWA`.

use crate::core::qso::QsoRecord;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Początek nazwy pola dodatkowego ADIF.
pub const EXTRA_PREFIX: char = '+';

/// Pola potwierdzeń i oznaczeń wysyłki: przywrócenie starej wersji nigdy ich nie cofa.
pub const CONFIRMATION_FIELDS: [&str; 18] = [
    "qsl_sent",
    "qsl_rcvd",
    "qsl_sent_date",
    "qsl_rcvd_date",
    "lotw_qsl_sent",
    "lotw_qsl_rcvd",
    "lotw_qslrdate",
    "lotw_qslsdate",
    "eqsl_qsl_sent",
    "eqsl_qsl_rcvd",
    "eqsl_qslrdate",
    "eqsl_qslsdate",
    "clublog_upload_status",
    "qrzcom_upload_status",
    "DCL_QSL_RCVD",
    "DCL_QSL_SENT",
    "DCL_QSLRDATE",
    "DCL_QSLSDATE",
];

/// Czy pole (nazwa z [`diff`]) opisuje potwierdzenie albo stan wymiany z serwisem, a nie treść QSO:
/// kolumny [`CONFIRMATION_FIELDS`] i ich odpowiedniki w `qso_extra`.
#[must_use]
pub fn is_confirmation_field(field: &str) -> bool {
    let name = field.trim_start_matches(EXTRA_PREFIX);
    CONFIRMATION_FIELDS.contains(&name)
        || name.contains("_QSO_UPLOAD_")
        || name.contains("_QSO_DOWNLOAD_")
        || (name.starts_with("APP_SPLOGBOOK_")
            && (name.contains("_UPLOAD_")
                || name.ends_with("_CHANGED")
                || name.ends_with("_MATCH")))
}

/// Zmiana jednego pola: wartość przed i po.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub field: String,
    pub before: Value,
    pub after: Value,
}

impl FieldChange {
    /// Ta sama zmiana w drugą stronę.
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            field: self.field.clone(),
            before: self.after.clone(),
            after: self.before.clone(),
        }
    }
}

/// Pole zmienione dwa razy: przez tę zmianę i przez kogoś innego.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldConflict {
    pub field: String,
    /// Wartość, od której zaczęła się zmiana.
    pub base: Value,
    /// Wartość, którą zmiana chce zapisać.
    pub wanted: Value,
    /// Wartość, która jest teraz w dzienniku.
    pub current: Value,
}

/// Co zrobić z polami, które zmieniły się w międzyczasie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnConflict {
    /// Niczego nie zapisuj i pokaż różnice.
    #[default]
    Ask,
    /// Zapisz wartości tej zmiany.
    Overwrite,
    /// Zapisz resztę, a sporne pola zostaw takie, jakie są.
    Keep,
}

/// Rekord jako pola po nazwie; `id` i dziennik nie są treścią QSO.
fn fields(qso: &QsoRecord) -> Map<String, Value> {
    let mut map = match serde_json::to_value(qso) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    for name in ["id", "journal_id", "extra_fields"] {
        map.remove(name);
    }
    for (name, value) in &qso.extra_fields {
        map.insert(format!("{EXTRA_PREFIX}{name}"), Value::from(value.as_str()));
    }
    map
}

/// Równość wartości pola. Częstotliwość odczytana z JSON może różnić się ostatnim bitem.
#[must_use]
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() <= x.abs().max(1.0) * 1e-12,
        _ => a == b,
    }
}

/// Pola, którymi różnią się dwie wersje QSO, w stałej kolejności.
#[must_use]
pub fn diff(before: &QsoRecord, after: &QsoRecord) -> Vec<FieldChange> {
    let (before, after) = (fields(before), fields(after));
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let value = |map: &Map<String, Value>, name: &str| map.get(name).cloned().unwrap_or_default();
    let mut changes: Vec<FieldChange> = names
        .into_iter()
        .map(|name| FieldChange {
            field: name.clone(),
            before: value(&before, name),
            after: value(&after, name),
        })
        .filter(|change| !same_value(&change.before, &change.after))
        .collect();
    changes.sort_by_key(|change| rank(&change.field));
    changes
}

/// Pola, które operator rozpoznaje od razu, są na początku listy.
fn rank(field: &str) -> usize {
    const FIRST: [&str; 9] = [
        "callsign", "band", "freq", "mode", "submode", "qso_date", "time_on", "rst_sent",
        "rst_rcvd",
    ];
    FIRST
        .iter()
        .position(|name| *name == field)
        .unwrap_or(FIRST.len())
}

/// Wynik nałożenia zmian na bieżący rekord.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub record: QsoRecord,
    /// Pola, których wartość naprawdę się zmienia.
    pub applied: usize,
    pub conflicts: Vec<FieldConflict>,
}

/// Nakłada zmiany na bieżący rekord. Pole, które ma już wartość docelową, nie jest konfliktem.
/// `Err`, gdy z pól nie da się złożyć rekordu (uszkodzona historia).
pub fn merge(
    current: &QsoRecord,
    changes: &[FieldChange],
    on_conflict: OnConflict,
) -> Result<Merged, serde_json::Error> {
    let mut map = fields(current);
    let mut applied = 0;
    let mut conflicts = Vec::new();
    for change in changes {
        let now = map.get(&change.field).cloned().unwrap_or_default();
        if same_value(&now, &change.after) {
            continue;
        }
        if !same_value(&now, &change.before) && on_conflict != OnConflict::Overwrite {
            if on_conflict == OnConflict::Ask {
                conflicts.push(FieldConflict {
                    field: change.field.clone(),
                    base: change.before.clone(),
                    wanted: change.after.clone(),
                    current: now,
                });
            }
            continue;
        }
        applied += 1;
        if change.after.is_null() && change.field.starts_with(EXTRA_PREFIX) {
            map.remove(&change.field);
        } else {
            map.insert(change.field.clone(), change.after.clone());
        }
    }
    let mut extra_fields = Vec::new();
    map.retain(|name, value| match name.strip_prefix(EXTRA_PREFIX) {
        Some(extra) => {
            let text = value.as_str().unwrap_or_default();
            extra_fields.push((extra.to_string(), text.to_string()));
            false
        }
        None => true,
    });
    extra_fields.sort();
    let mut record: QsoRecord = serde_json::from_value(Value::Object(map))?;
    record.id = current.id;
    record.journal_id.clone_from(&current.journal_id);
    record.extra_fields = extra_fields;
    Ok(Merged {
        record,
        applied,
        conflicts,
    })
}

/// Migawka z `qso_history`. Częstotliwość wraca dokładnie taka, jaka została zapisana, choć
/// odczyt liczby z tekstu może zgubić ostatni bit.
pub fn from_snapshot(json: &str) -> Result<QsoRecord, serde_json::Error> {
    let mut qso: QsoRecord = serde_json::from_str(json)?;
    for freq in [&mut qso.freq, &mut qso.freq_rx].into_iter().flatten() {
        let rounded = (*freq * 1e9).round() / 1e9;
        if (rounded - *freq).abs() <= freq.abs() * 1e-15 {
            *freq = rounded;
        }
    }
    Ok(qso)
}

/// Wartość pola jako tekst; brak wartości to pusty napis.
#[must_use]
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[path = "qso_change_tests.rs"]
mod tests;
