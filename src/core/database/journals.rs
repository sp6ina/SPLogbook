// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::LogDatabase;
use crate::core::i18n::{Language, Msg, key, tr};
use rusqlite::{OptionalExtension, Result, params};
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub enum JournalError {
    CannotDeleteDefault,
    CannotDeleteActive,
    NotFound(String),
    /// Tyle QSO jest już w dzienniku, do którego miały przejść.
    Duplicates {
        count: usize,
        target: String,
    },
    /// Dziennik czeka na odpowiedź, jakim znakiem zrobiono jego QSO.
    OpenCall(String),
    Sql(String),
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CannotDeleteDefault => write!(f, "Cannot delete default journal."),
            Self::CannotDeleteActive => {
                write!(
                    f,
                    "Cannot delete active journal. Switch active journal first."
                )
            }
            Self::NotFound(id) => write!(f, "Journal '{id}' does not exist."),
            Self::Duplicates { count, target } => {
                write!(f, "Journal '{target}' already has {count} of these QSOs.")
            }
            Self::OpenCall(id) => write!(f, "Journal '{id}' waits for its own call decision."),
            Self::Sql(detail) => write!(f, "Database error: {detail}"),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<rusqlite::Error> for JournalError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e.to_string())
    }
}

impl JournalError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::CannotDeleteDefault => Msg::new(key::JOURNAL_CANNOT_DELETE_DEFAULT),
            Self::CannotDeleteActive => Msg::new(key::JOURNAL_CANNOT_DELETE_ACTIVE),
            Self::NotFound(id) => Msg::new(key::JOURNAL_NOT_FOUND).arg("id", id),
            Self::Duplicates { count, .. } => {
                Msg::new(key::JOURNAL_DELETE_DUPLICATES).arg("count", count)
            }
            Self::OpenCall(_) => Msg::new(key::OPEN_CALL_FIRST),
            Self::Sql(detail) => Msg::new(key::JOURNAL_DATABASE_ERROR).arg("detail", detail),
        }
    }
}

/// Dla zapisów wiersza dziennika, które oddają zwykły błąd SQLite.
fn as_sqlite(error: JournalError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

/// Identyfikator dziennika, który program zakłada razem z bazą.
pub const DEFAULT_JOURNAL_ID: &str = "DEFAULT";

/// Nazwa, którą ten dziennik dostaje w bazie ([`super::migrations::MIGRATION_1_SQL`]). W oknach
/// pokazuje ją [`shown_journal_name`].
pub const DEFAULT_JOURNAL_NAME: &str = "Główny Dziennik";

/// Nazwa dziennika do pokazania w oknie: nadana przez program jest w języku programu, a wpisana
/// przez operatora zostaje bez zmian. Do bazy, plików i serwisów trafia nazwa zapisana.
#[must_use]
pub fn shown_journal_name<'a>(id: &str, name: &'a str, lang: Language) -> &'a str {
    if id == DEFAULT_JOURNAL_ID && name == DEFAULT_JOURNAL_NAME {
        tr(key::JOURNAL_DEFAULT_NAME, lang)
    } else {
        name
    }
}

/// Reprezentacja profilu / dziennika łączności (Wielodziennikowość)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Journal {
    pub id: String,
    pub name: String,
    pub station_callsign: String,
    pub operator: String,
    pub my_gridsquare: String,
    pub my_pga: String,
    pub description: String,
    pub is_default: bool,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            id: DEFAULT_JOURNAL_ID.to_string(),
            name: DEFAULT_JOURNAL_NAME.to_string(),
            station_callsign: String::new(),
            operator: String::new(),
            my_gridsquare: String::new(),
            my_pga: String::new(),
            description: String::new(),
            is_default: true,
        }
    }
}

impl Journal {
    /// Nazwa do pokazania w oknie ([`shown_journal_name`]).
    #[must_use]
    pub fn shown_name(&self, lang: Language) -> &str {
        shown_journal_name(&self.id, &self.name, lang)
    }
}

impl LogDatabase {
    /// Pobiera listę wszystkich zdefiniowanych dzienników (profili)
    pub fn get_all_journals(&self) -> Result<Vec<Journal>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, station_callsign, operator, my_gridsquare, my_pga, description, is_default
             FROM journals ORDER BY is_default DESC, name ASC"
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Journal {
                id: row.get(0)?,
                name: row.get(1)?,
                station_callsign: row.get(2)?,
                operator: row.get(3)?,
                my_gridsquare: row.get(4)?,
                my_pga: row.get(5)?,
                description: row.get(6)?,
                is_default: row.get::<_, i32>(7)? == 1,
            })
        })?;
        let mut res = Vec::new();
        for r in rows {
            res.push(r?);
        }
        Ok(res)
    }

    /// Tworzy nowy dziennik (profil)
    /// Nowy dziennik. Historia usuniętego o tym samym kodzie do niego nie należy: zostaje przy
    /// QSO, które z niego przeniesiono, ale nie jest działaniem do cofnięcia w nowym.
    pub fn create_journal(&self, j: &Journal) -> Result<()> {
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE qso_history SET journal_id = journal_id || '#removed' WHERE journal_id = ?1 \
             AND NOT EXISTS (SELECT 1 FROM qso_records WHERE journal_id = ?1)",
            params![j.id],
        )?;
        tx.execute(
            "INSERT INTO journals (id, name, station_callsign, operator, my_gridsquare, my_pga, description, is_default)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![j.id, j.name, j.station_callsign, j.operator, j.my_gridsquare, j.my_pga, j.description, i32::from(j.is_default)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Aktualizuje cały wiersz dziennika. QSO bez własnego znaku zachowują dotychczasowy znak
    /// dziennika ([`super::journal_change`]).
    pub fn update_journal(&self, j: &Journal) -> Result<()> {
        self.change_journal(j, |tx| {
            tx.execute(
                "UPDATE journals SET name = ?2, station_callsign = ?3, operator = ?4,
                 my_gridsquare = ?5, my_pga = ?6, description = ?7, is_default = ?8
                 WHERE id = ?1",
                params![
                    j.id,
                    j.name,
                    j.station_callsign,
                    j.operator,
                    j.my_gridsquare,
                    j.my_pga,
                    j.description,
                    i32::from(j.is_default)
                ],
            )
        })
        .map_err(as_sqlite)?;
        Ok(())
    }

    /// Zapisuje dane stacji dziennika bez zmiany nazwy, opisu i znacznika aktywności. QSO bez
    /// własnego znaku zachowują dotychczasowy znak dziennika.
    pub fn update_journal_station(&self, j: &Journal) -> Result<()> {
        self.change_journal(j, |tx| {
            tx.execute(
                "UPDATE journals SET station_callsign = ?2, operator = ?3,
                 my_gridsquare = ?4, my_pga = ?5
                 WHERE id = ?1",
                params![
                    j.id,
                    j.station_callsign,
                    j.operator,
                    j.my_gridsquare,
                    j.my_pga
                ],
            )
        })
        .map_err(as_sqlite)?;
        Ok(())
    }

    /// Pobiera dziennik o podanym identyfikatorze.
    pub fn get_journal(&self, id: &str) -> Result<Option<Journal>> {
        Ok(self.get_all_journals()?.into_iter().find(|j| j.id == id))
    }

    /// Znak stacji zapisany w dzienniku; `None`, gdy dziennik go nie ma.
    pub fn journal_own_call(&self, id: &str) -> Result<Option<String>> {
        let call: Option<String> = self
            .conn
            .prepare_cached("SELECT station_callsign FROM journals WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        Ok(call.and_then(|call| crate::core::own_station::own_call(&call)))
    }

    /// Znak, który w pliku i w wysyłce dostaje QSO zapisane bez własnego. `None` także wtedy, gdy
    /// dziennik czeka na odpowiedź operatora ([`crate::core::open_calls`]).
    pub fn known_own_call(&self, id: &str) -> Result<Option<String>> {
        if self.open_calls.contains(id) {
            return Ok(None);
        }
        self.journal_own_call(id)
    }

    /// Dzienniki, których znak nie jest pewny.
    #[must_use]
    pub fn open_calls(&self) -> &crate::core::open_calls::OpenCalls {
        &self.open_calls
    }

    /// Usuwa dziennik, a jego QSO przenosi do `DEFAULT` ([`Self::delete_journal_into`]).
    pub fn delete_journal(&self, id: &str) -> Result<(), JournalError> {
        self.delete_journal_into(id, "DEFAULT").map(|_| ())
    }

    /// Pobiera aktywny / domyślny dziennik. Propaguje błędy SQL zamiast je maskować.
    pub fn get_active_journal(&self) -> Result<Journal> {
        self.conn.query_row(
            "SELECT id, name, station_callsign, operator, my_gridsquare, my_pga, description, is_default
             FROM journals WHERE is_default = 1 LIMIT 1",
            [],
            |row| {
                Ok(Journal {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    station_callsign: row.get(2)?,
                    operator: row.get(3)?,
                    my_gridsquare: row.get(4)?,
                    my_pga: row.get(5)?,
                    description: row.get(6)?,
                    is_default: row.get::<_, i32>(7)? == 1,
                })
            },
        )
    }

    /// Ustawia wybrany dziennik jako domyślny (aktywny). Waliduje istnienie
    /// dziennika i przełącza atomowo, aby nigdy nie zostawić bazy bez aktywnego
    /// dziennika.
    pub fn set_active_journal(&self, id: &str) -> Result<(), JournalError> {
        let exists: bool = self
            .conn
            .prepare("SELECT 1 FROM journals WHERE id = ?1")
            .map_err(|e| JournalError::Sql(e.to_string()))?
            .exists(params![id])
            .map_err(|e| JournalError::Sql(e.to_string()))?;
        if !exists {
            return Err(JournalError::NotFound(id.to_string()));
        }

        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| JournalError::Sql(e.to_string()))?;
        tx.execute("UPDATE journals SET is_default = 0", [])
            .map_err(|e| JournalError::Sql(e.to_string()))?;
        tx.execute(
            "UPDATE journals SET is_default = 1 WHERE id = ?1",
            params![id],
        )
        .map_err(|e| JournalError::Sql(e.to_string()))?;
        tx.commit().map_err(|e| JournalError::Sql(e.to_string()))?;
        Ok(())
    }
}
