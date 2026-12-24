// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wymiana znana sprzed łączności (`v1.6.0`, Bramka `#2`): z własnego dziennika i z pliku
//! Call History. Raport, numer kolejny i czas nigdy nie pochodzą z historii, a dane zależne od
//! miejsca przy innym znaku tej samej stacji (`/P`) są tylko podpowiedzią.

use crate::core::call_history::{CallHistory, Column, NewRow, Row};
use crate::core::call_suggestions::Pattern;
use crate::core::contest_multipliers::normalize_us_ve_mult;
use crate::core::exchange::{ExchangeField, fits, read_fields, read_token};
use crate::core::qso::QsoRecord;
use std::collections::HashSet;

/// Skąd pochodzi wartość.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    OwnLog,
    File,
}

/// Wartość jednego pola wymiany z historii.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub field: ExchangeField,
    pub value: String,
    pub origin: Origin,
    /// Dana miejsca ze znaku podstawowego, choć stacja nadaje z innego.
    pub other_place: bool,
}

/// Wartości z jednego źródła; `base_call` = znaleziono tylko znak podstawowy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub origin: Origin,
    pub base_call: bool,
    pub values: Vec<(ExchangeField, String)>,
}

/// Wymiana do wpisania i to, czego nie da się wpisać na właściwe miejsce.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    /// Pusta, gdy historia nie zna niczego, co stoi zaraz po raporcie.
    pub text: String,
    pub used: Vec<Fact>,
    pub hints: Vec<Fact>,
}

/// Czy wartość pola może pochodzić z historii (numer kolejny zmienia się co łączność).
fn is_lasting(field: ExchangeField, value: &str) -> bool {
    use ExchangeField as F;
    match field {
        F::Rst | F::Serial | F::Time => false,
        F::EaProvinceOrSerial | F::CantonOrSerial | F::SerialOrVoivodeship => {
            !value.bytes().all(|b| b.is_ascii_digit())
        }
        _ => true,
    }
}

/// Czy pierwszy element wpisu jest raportem, a nie strefą bez raportu (`05 CT`).
fn looks_like_a_report(token: &str) -> bool {
    fits(ExchangeField::Rst, token)
        && (token.len() > 2 || token.starts_with(['4', '5']) && !token.ends_with('0'))
}

/// Czy pole może w ogóle mieć wartość z historii.
fn can_be_known(field: ExchangeField) -> bool {
    use ExchangeField as F;
    !matches!(field, F::Rst | F::Serial | F::Time)
}

/// Czy wartość zależy od miejsca, z którego stacja nadaje.
fn depends_on_place(field: ExchangeField, value: &str) -> bool {
    use ExchangeField as F;
    match field {
        F::StateOrPower => normalize_us_ve_mult(value).is_some(),
        F::Name | F::Age | F::Year | F::Power | F::Category => false,
        _ => true,
    }
}

/// Wymiana odebrana w dawnym QSO; `SRX_STRING` jest zapisywany bez raportu.
#[must_use]
pub fn from_log(fields: &[ExchangeField], qso: &QsoRecord) -> Vec<(ExchangeField, String)> {
    let received = qso.srx_string.as_deref().unwrap_or_default();
    let without_report = match fields {
        [ExchangeField::Rst, rest @ ..] => rest,
        all => all,
    };
    let mut values = read_fields(without_report, received, false);
    values.retain(|(field, value)| is_lasting(*field, value));
    values
}

/// Wartości pól wymiany z wiersza Call History; `Exch1` zastępuje brakującą kolumnę pola.
#[must_use]
pub fn from_row(fields: &[ExchangeField], row: Row<'_>) -> Vec<(ExchangeField, String)> {
    fields
        .iter()
        .filter_map(|field| Some((*field, value_from_row(*field, row)?)))
        .collect()
}

fn value_from_row(field: ExchangeField, row: Row<'_>) -> Option<String> {
    use Column as C;
    use ExchangeField as F;
    let columns: &[Column] = match field {
        F::Rst | F::Serial | F::Time => return None,
        F::Zone => &[C::CqZone, C::Exch1],
        F::ItuZone | F::ZoneOrHq => &[C::ItuZone, C::Exch1],
        F::StateOrZone => &[C::State, C::CqZone, C::Exch1],
        F::StateOrPower => &[C::State, C::Power, C::Exch1],
        F::State | F::OptionalState => &[C::State, C::Exch1],
        F::Section => &[C::Sect, C::Exch1],
        F::Grid => &[C::Loc1, C::Exch1],
        F::Name => &[C::Name],
        F::Power => &[C::Power, C::Exch1],
        F::Year => &[C::Exch1, C::Ck],
        F::Qth => &[C::Misc, C::Exch1],
        F::EaProvinceOrSerial | F::CantonOrSerial | F::SerialOrVoivodeship | F::Voivodeship => {
            &[C::Exch1, C::State, C::Sect]
        }
        F::District => &[C::Exch1, C::State, C::Sect],
        F::Age | F::Iota | F::Hq | F::Category => &[C::Exch1],
    };
    columns
        .iter()
        .map(|column| (*column, row.get(*column).to_uppercase()))
        .find(|(column, value)| {
            // Stan poza W/VE w zawodach „stan albo …” to nie wymiana tej stacji.
            let other_country = *column == C::State
                && matches!(field, F::StateOrZone | F::StateOrPower | F::OptionalState)
                && normalize_us_ve_mult(value).is_none();
            !other_country && fits(field, value) && is_lasting(field, value)
        })
        .map(|(_, value)| value)
}

/// Składa wymianę z pierwszych źródeł, które znają kolejne pola. `rst` to raport programu,
/// potrzebny tylko po to, żeby dalsze pola stały na swoich miejscach.
#[must_use]
pub fn propose(fields: &[ExchangeField], rst: &str, sources: &[Source]) -> Proposal {
    let facts: Vec<Fact> = sources
        .iter()
        .flat_map(|source| {
            source.values.iter().map(|(field, value)| Fact {
                field: *field,
                value: value.clone(),
                origin: source.origin,
                other_place: source.base_call && depends_on_place(*field, value),
            })
        })
        .collect();
    let mut tokens: Vec<&str> = Vec::new();
    let mut proposal = Proposal::default();
    let mut complete = true;
    for field in fields {
        let known = facts.iter().find(|f| f.field == *field && !f.other_place);
        if *field == ExchangeField::Rst {
            tokens.push(rst);
        } else if let Some(fact) = known {
            tokens.push(&fact.value);
            proposal.used.push(fact.clone());
        } else if !field.is_optional() {
            complete = false;
            break;
        }
    }
    if !proposal.used.is_empty() {
        proposal.text = tokens.join(" ");
        if !complete {
            proposal.text.push(' ');
        }
    }
    for fact in facts {
        let mut shown = proposal.used.iter().chain(&proposal.hints);
        if !shown.any(|f| f.field == fact.field && same_value(&f.value, &fact.value)) {
            proposal.hints.push(fact);
        }
    }
    proposal
}

impl Proposal {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.used.is_empty() && self.hints.is_empty()
    }

    /// Pola, w których odebrana wymiana `text` różni się od historii: znana i odebrana wartość.
    /// `cut` = na CW także cyfry skrócone.
    #[must_use]
    pub fn differences(
        &self,
        fields: &[ExchangeField],
        text: &str,
        cut: bool,
    ) -> Vec<(Fact, String)> {
        read_fields(fields, text, cut)
            .into_iter()
            .filter_map(|(field, received)| {
                let known = self.used.iter().chain(&self.hints);
                let mut known = known.filter(|f| f.field == field && !f.other_place);
                let first = known.next()?;
                let agrees = same_value(&first.value, &received)
                    || known.any(|f| same_value(&f.value, &received));
                (!agrees && is_lasting(field, &received)).then(|| (first.clone(), received))
            })
            .collect()
    }
}

/// `05` i `5`, `EU-115` i `eu115` to ta sama wartość.
fn same_value(a: &str, b: &str) -> bool {
    if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
        return a == b;
    }
    let plain = |text: &str| -> String {
        text.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect()
    };
    plain(a) == plain(b)
}

/// Znak pasujący do wpisanej wymiany i zgodne wartości.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub call: String,
    pub values: Vec<String>,
}

/// Wpisane elementy wymiany do odwrotnego szukania; `None`, gdy jest ich za mało. Potrzebne są
/// dwie zgodne dane; fragment znaku (od 2 znaków) liczy się jako jedna z nich.
#[must_use]
pub fn reverse_query(
    fields: &[ExchangeField],
    text: &str,
    fragment: &str,
    cut: bool,
) -> Option<Vec<String>> {
    let mut typed: Vec<String> = text.split_whitespace().map(str::to_uppercase).collect();
    let is_report = |token: &String| {
        read_token(ExchangeField::Rst, token, cut).is_some_and(|t| looks_like_a_report(&t))
    };
    if fields.first() == Some(&ExchangeField::Rst) && typed.first().is_some_and(is_report) {
        typed.remove(0);
    }
    let typed: Vec<String> = typed
        .iter()
        .filter_map(|token| {
            let possible = fields.iter().filter(|f| can_be_known(**f));
            possible
                .filter_map(|f| Some((*f, read_token(*f, token, cut)?)))
                .find(|(field, value)| is_lasting(*field, value))
                .map(|(_, value)| value)
        })
        .collect();
    let facts = typed.len() + usize::from(fragment.trim().len() >= 2);
    (!typed.is_empty() && facts >= 2).then_some(typed)
}

/// Znaki z historii zgodne z każdym elementem `typed`, najwyżej `limit`.
#[must_use]
pub fn reverse_search(
    history: &CallHistory,
    fields: &[ExchangeField],
    typed: &[String],
    fragment: &str,
    limit: usize,
) -> Vec<Match> {
    let pattern = Pattern::new(fragment);
    history
        .rows()
        .filter(|row| pattern.as_ref().is_none_or(|p| p.fit(row.call()).is_some()))
        .filter_map(|row| {
            let mut free = from_row(fields, row);
            let mut values = Vec::new();
            for token in typed {
                let at = free.iter().position(|(_, v)| same_value(v, token))?;
                values.push(free.swap_remove(at).1);
            }
            Some(Match {
                call: row.call().to_string(),
                values,
            })
        })
        .take(limit)
        .collect()
}

/// Wiersze Call History z ostatnich QSO każdej stacji w zawodach `contest_id`. Stacje bez danych,
/// które da się użyć ponownie, są pomijane.
#[must_use]
pub fn rows_from_log<'a>(
    fields: &[ExchangeField],
    contest_id: &str,
    qsos: impl IntoIterator<Item = &'a QsoRecord>,
) -> Vec<NewRow> {
    let mut of_contest: Vec<&QsoRecord> = qsos
        .into_iter()
        .filter(|q| is_of_contest(q, contest_id))
        .collect();
    of_contest
        .sort_by_cached_key(|q| std::cmp::Reverse(crate::core::database::schema::chrono_key(q)));
    let mut seen = HashSet::new();
    of_contest
        .into_iter()
        .filter_map(|qso| {
            let call = qso.callsign.trim().to_uppercase();
            let mut values: Vec<(Column, String)> = Vec::new();
            let mut put = |column: Column, value: &str| {
                if !value.trim().is_empty() && !values.iter().any(|(c, _)| *c == column) {
                    values.push((column, value.trim().to_string()));
                }
            };
            for (field, value) in from_log(fields, qso) {
                put(column_of(field, &value), &value);
            }
            put(Column::Name, qso.name.as_deref().unwrap_or_default());
            (!values.is_empty() && seen.insert(call.clone())).then_some(NewRow { call, values })
        })
        .collect()
}

#[must_use]
pub fn is_of_contest(qso: &QsoRecord, contest_id: &str) -> bool {
    let id = qso.contest_id.as_deref().unwrap_or_default().trim();
    !id.is_empty() && id.eq_ignore_ascii_case(contest_id.trim())
}

/// Kolumna, z której [`from_row`] odczyta tę wartość z powrotem.
fn column_of(field: ExchangeField, value: &str) -> Column {
    use ExchangeField as F;
    let number = value.bytes().all(|b| b.is_ascii_digit());
    match field {
        F::Zone => Column::CqZone,
        F::StateOrZone if number => Column::CqZone,
        F::ItuZone => Column::ItuZone,
        F::ZoneOrHq if number => Column::ItuZone,
        F::StateOrZone | F::StateOrPower | F::OptionalState
            if normalize_us_ve_mult(value).is_some() =>
        {
            Column::State
        }
        F::State => Column::State,
        F::Section => Column::Sect,
        F::Grid => Column::Loc1,
        F::Name => Column::Name,
        F::Power => Column::Power,
        F::Qth => Column::Misc,
        _ => Column::Exch1,
    }
}

#[cfg(test)]
#[path = "exchange_history_tests.rs"]
mod tests;
