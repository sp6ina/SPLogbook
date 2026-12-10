// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Migracja 12 (`v1.5.0` #4, roadmapa v3 §5.2 p. 2) — wyłącznie addytywna:
//!
//! * `chrono_utc` (sekundy UTC albo `NULL`, [`super::schema::chrono_utc_sql`]) i indeksy
//!   `(journal_id, chrono_utc, id)`, `(journal_id, callsign, chrono_utc, id)`; zapisy aplikacji
//!   liczą go w `QSO_SQL`, a triggery `qso_chrono_*` poprawiają każdy inny zapis (surowy SQL,
//!   narzędzia) — tylko gdy wartość różni się od wyliczonej;
//! * `tx_id` — identyfikator nadajnika Cabrillo (`0..=9`);
//! * `qso_fts` — FTS5 `trigram` bez przechowywanej treści (`content=''`,
//!   `contentless_delete=1`) na znaku, nazwie, QTH, komentarzu, `NOTES` z `qso_extra` i
//!   referencjach IOTA/SOTA/POTA, utrzymywane triggerami; import partiami wstrzymuje je flagą
//!   `fts_control.suspended` w tej samej transakcji pisarza;
//! * `agg_journal_slot` — liczniki DXCC i WAZ (dziennik, encja, pasmo, emisja, rok; zrobione,
//!   potwierdzone kartą / LoTW / eQSL) utrzymywane triggerami; Bramka #6 dodaje kolejne dyplomy
//!   w tej samej tabeli (`QsoDelta`);
//! * `qso_history` — sam DDL pod trwałe undo i op-log (zapis od Bramki #6);
//! * usunięcie indeksów zastąpionych lub nieużywanych ([`DROPPED_INDEXES`], strażnik
//!   `EXPLAIN QUERY PLAN`).

use super::schema::chrono_utc_sql;
use rusqlite::Connection;

/// Wiersz `qso_fts` dla rekordu `r` (notatki z `qso_extra`, referencje w jednym polu).
pub(super) const FTS_ROW_SELECT: &str = "SELECT r.id, r.callsign, r.name, r.qth, r.comment, \
     (SELECT e.value FROM qso_extra e WHERE e.qso_id = r.id AND e.field = 'NOTES'), \
     concat_ws(' ', r.iota, r.sota_ref, r.pota_ref) FROM qso_records r";

/// Kolumny `qso_fts` w kolejności [`FTS_ROW_SELECT`].
pub(super) const FTS_INSERT: &str =
    "INSERT INTO qso_fts(rowid, callsign, name, qth, comment, notes, refs)";

const FTS_ACTIVE: &str = "(SELECT suspended FROM fts_control WHERE id = 1) = 0";

/// Indeksy usunięte przez migrację 12 (O11) z ich pierwotną definicją (odtwarzaną przy
/// wycofaniu). Podstawa: `EXPLAIN QUERY PLAN` wszystkich zapytań produkcyjnych na
/// `qso_records` (strażnik `v150_m12_explain_query_plan_guard`):
/// * zastąpione przez indeksy `chrono_utc`: `idx_qso_journal_chrono`,
///   `idx_qso_journal_call_chrono`;
/// * prefiks innego indeksu: `idx_qso_journal` (→ `idx_qso_journal_chrono_utc`,
///   `idx_qso_identity_unique`), `idx_qso_callsign` (→ `idx_qso_composite`), `idx_qso_date`
///   (prefiks `idx_qso_date_time`);
/// * nie wybierane przez planistę dla żadnego zapytania produkcyjnego (niska selektywność albo
///   brak predykatu): `idx_qso_date_time`, `idx_qso_band`, `idx_qso_mode`, `idx_qso_lotw`,
///   `idx_qso_eqsl`, `idx_qso_cqz`, `idx_qso_country`, `idx_qso_pga`, `idx_qso_freq`.
///
/// Zostają: `idx_qso_identity_unique`, `idx_qso_qsl_match`, `idx_qso_composite` (worked-before),
/// `idx_qso_dxcc` (statystyka DXCC) oraz oba indeksy `chrono_utc`.
pub const DROPPED_INDEXES: &[&str] = &[
    "idx_qso_journal_chrono",
    "idx_qso_journal_call_chrono",
    "idx_qso_journal",
    "idx_qso_callsign",
    "idx_qso_date",
    "idx_qso_date_time",
    "idx_qso_band",
    "idx_qso_mode",
    "idx_qso_lotw",
    "idx_qso_eqsl",
    "idx_qso_cqz",
    "idx_qso_country",
    "idx_qso_pga",
    "idx_qso_freq",
];

/// Pierwotne definicje indeksów z [`DROPPED_INDEXES`] spoza migracji 10 (wycofanie migracji 12).
#[cfg(test)]
const DROPPED_INDEX_DDL: &str =
    "CREATE INDEX IF NOT EXISTS idx_qso_journal ON qso_records(journal_id);
     CREATE INDEX IF NOT EXISTS idx_qso_callsign ON qso_records(callsign);
     CREATE INDEX IF NOT EXISTS idx_qso_date ON qso_records(qso_date);
     CREATE INDEX IF NOT EXISTS idx_qso_date_time ON qso_records(qso_date, time_on);
     CREATE INDEX IF NOT EXISTS idx_qso_band ON qso_records(band);
     CREATE INDEX IF NOT EXISTS idx_qso_mode ON qso_records(mode);
     CREATE INDEX IF NOT EXISTS idx_qso_lotw ON qso_records(lotw_qsl_rcvd);
     CREATE INDEX IF NOT EXISTS idx_qso_eqsl ON qso_records(eqsl_qsl_rcvd);
     CREATE INDEX IF NOT EXISTS idx_qso_cqz ON qso_records(cqz);
     CREATE INDEX IF NOT EXISTS idx_qso_country ON qso_records(country);
     CREATE INDEX IF NOT EXISTS idx_qso_pga ON qso_records(pga_ref);
     CREATE INDEX IF NOT EXISTS idx_qso_freq ON qso_records(freq);";

/// Dyplomy liczone triggerami SQL w `agg_journal_slot` (Bramka #4): dyplom, encja, warunek
/// zaliczenia (jak `AwardsEngine::register_qso_full`: DXCC dla każdego `dxcc`, WAZ dla stref
/// CQ `1..=40`).
const SQL_AWARDS: &[(&str, &str, &str)] = &[
    ("DXCC", "CAST({p}.dxcc AS TEXT)", "{p}.dxcc IS NOT NULL"),
    ("WAZ", "CAST({p}.cqz AS TEXT)", "{p}.cqz BETWEEN 1 AND 40"),
];

/// Klucz slotu rekordu `{p}`: dziennik, pasmo (bez zmian, jak w `AwardsEngine`), emisja wielkimi
/// literami, rok z `qso_date`.
const SLOT_KEY: [&str; 4] = [
    "COALESCE({p}.journal_id, 'DEFAULT')",
    "{p}.band",
    "UPPER({p}.mode)",
    "CAST(substr(REPLACE({p}.qso_date, '-', ''), 1, 4) AS INTEGER)",
];

/// Potwierdzenia jak w `AwardsEngine` (dokładnie `'Y'`): karta, LoTW, eQSL.
const CONFIRMATIONS: [&str; 3] = [
    "({p}.qsl_rcvd IS 'Y')",
    "({p}.lotw_qsl_rcvd IS 'Y')",
    "({p}.eqsl_qsl_rcvd IS 'Y')",
];

fn with_prefix(template: &str, prefix: &str) -> String {
    template.replace("{p}", prefix)
}

/// `SELECT` liczników z `qso_records` (`GROUP BY`) — wypełnienie w migracji i wzorzec testu
/// różnicowego triggerów (roadmapa v3 §5.7).
#[must_use]
pub fn agg_group_by_sql() -> String {
    SQL_AWARDS
        .iter()
        .map(|(award, entity, predicate)| {
            let key = SLOT_KEY.map(|k| with_prefix(k, "q"));
            let conf = CONFIRMATIONS.map(|c| format!("SUM({})", with_prefix(c, "q")));
            format!(
                "SELECT {j} AS journal_id, '{award}' AS award, {e} AS entity, {b} AS band, \
                 {m} AS mode, {y} AS year, COUNT(*) AS worked, {cp} AS conf_paper, \
                 {cl} AS conf_lotw, {ce} AS conf_eqsl FROM qso_records q WHERE {w} \
                 GROUP BY 1, 2, 3, 4, 5, 6",
                j = key[0],
                b = key[1],
                m = key[2],
                y = key[3],
                e = with_prefix(entity, "q"),
                w = with_prefix(predicate, "q"),
                cp = conf[0],
                cl = conf[1],
                ce = conf[2],
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ")
}

/// Instrukcje dodające rekord `new` do liczników.
fn agg_increment(prefix: &str) -> String {
    SQL_AWARDS
        .iter()
        .map(|(award, entity, predicate)| {
            let key = SLOT_KEY.map(|k| with_prefix(k, prefix));
            let conf = CONFIRMATIONS.map(|c| with_prefix(c, prefix));
            format!(
                "INSERT INTO agg_journal_slot (journal_id, award, entity, band, mode, year, \
                 worked, conf_paper, conf_lotw, conf_eqsl) \
                 SELECT {j}, '{award}', {e}, {b}, {m}, {y}, 1, {cp}, {cl}, {ce} WHERE {w} \
                 ON CONFLICT (journal_id, award, entity, band, mode, year) DO UPDATE SET \
                 worked = worked + excluded.worked, conf_paper = conf_paper + excluded.conf_paper, \
                 conf_lotw = conf_lotw + excluded.conf_lotw, conf_eqsl = conf_eqsl + excluded.conf_eqsl;",
                j = key[0],
                b = key[1],
                m = key[2],
                y = key[3],
                e = with_prefix(entity, prefix),
                w = with_prefix(predicate, prefix),
                cp = conf[0],
                cl = conf[1],
                ce = conf[2],
            )
        })
        .collect::<Vec<_>>()
        .concat()
}

/// Instrukcje odejmujące rekord `old` i usuwające wyzerowane sloty (tylko DXCC/WAZ).
fn agg_decrement(prefix: &str) -> String {
    SQL_AWARDS
        .iter()
        .map(|(award, entity, predicate)| {
            let key = SLOT_KEY.map(|k| with_prefix(k, prefix));
            let conf = CONFIRMATIONS.map(|c| with_prefix(c, prefix));
            let slot = format!(
                "award = '{award}' AND journal_id = {j} AND entity = {e} AND band = {b} \
                 AND mode = {m} AND year = {y}",
                j = key[0],
                b = key[1],
                m = key[2],
                y = key[3],
                e = with_prefix(entity, prefix),
            );
            let present = with_prefix(predicate, prefix);
            format!(
                "UPDATE agg_journal_slot SET worked = worked - 1, \
                 conf_paper = conf_paper - {cp}, conf_lotw = conf_lotw - {cl}, \
                 conf_eqsl = conf_eqsl - {ce} WHERE {present} AND {slot}; \
                 DELETE FROM agg_journal_slot WHERE {present} AND {slot} AND worked = 0 \
                 AND conf_paper = 0 AND conf_lotw = 0 AND conf_eqsl = 0;",
                cp = conf[0],
                cl = conf[1],
                ce = conf[2],
            )
        })
        .collect::<Vec<_>>()
        .concat()
}

/// Odświeża wiersz FTS rekordu `id`: zawsze `DELETE`, potem pełny `INSERT` — tylko gdy rekord
/// nadal istnieje (usunięcie QSO kaskadą `qso_extra` niczego nie wstawia).
fn fts_refresh(id: &str) -> String {
    format!(
        "DELETE FROM qso_fts WHERE rowid = {id}; {FTS_INSERT} {FTS_ROW_SELECT} WHERE r.id = {id};"
    )
}

/// DDL i triggery migracji 12 (bez `ALTER TABLE`, wypełnienia i usuwania indeksów).
fn schema_sql() -> String {
    let new_refresh = format!("{FTS_INSERT} {FTS_ROW_SELECT} WHERE r.id = new.id;");
    let new_extra_refresh = fts_refresh("new.qso_id");
    let old_extra_refresh = fts_refresh("old.qso_id");
    let chrono_new = chrono_utc_sql("new.qso_date", "new.time_on");
    let agg_new = agg_increment("new");
    let agg_old = agg_decrement("old");
    format!(
        "CREATE INDEX IF NOT EXISTS idx_qso_journal_chrono_utc
            ON qso_records(journal_id, chrono_utc, id);
         CREATE INDEX IF NOT EXISTS idx_qso_journal_call_chrono_utc
            ON qso_records(journal_id, callsign, chrono_utc, id);

         CREATE TRIGGER IF NOT EXISTS qso_chrono_ai AFTER INSERT ON qso_records
            WHEN new.chrono_utc IS NOT {chrono_new}
            BEGIN UPDATE qso_records SET chrono_utc = {chrono_new} WHERE id = new.id; END;
         CREATE TRIGGER IF NOT EXISTS qso_chrono_au
            AFTER UPDATE OF qso_date, time_on, chrono_utc ON qso_records
            WHEN new.chrono_utc IS NOT {chrono_new}
            BEGIN UPDATE qso_records SET chrono_utc = {chrono_new} WHERE id = new.id; END;

         CREATE VIRTUAL TABLE IF NOT EXISTS qso_fts USING fts5(
            callsign, name, qth, comment, notes, refs,
            content = '', contentless_delete = 1, tokenize = 'trigram');
         CREATE TABLE IF NOT EXISTS fts_control (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            suspended INTEGER NOT NULL DEFAULT 0 CHECK (suspended IN (0, 1)));
         INSERT OR IGNORE INTO fts_control (id, suspended) VALUES (1, 0);

         CREATE TRIGGER IF NOT EXISTS qso_fts_ai AFTER INSERT ON qso_records
            WHEN {FTS_ACTIVE}
            BEGIN {FTS_INSERT} {FTS_ROW_SELECT} WHERE r.id = new.id; END;
         CREATE TRIGGER IF NOT EXISTS qso_fts_au
            AFTER UPDATE OF callsign, name, qth, comment, iota, sota_ref, pota_ref ON qso_records
            WHEN {FTS_ACTIVE}
            BEGIN DELETE FROM qso_fts WHERE rowid = old.id; {new_refresh} END;
         CREATE TRIGGER IF NOT EXISTS qso_fts_ad AFTER DELETE ON qso_records
            BEGIN DELETE FROM qso_fts WHERE rowid = old.id; END;
         CREATE TRIGGER IF NOT EXISTS qso_fts_extra_ai AFTER INSERT ON qso_extra
            WHEN new.field = 'NOTES' AND {FTS_ACTIVE}
            BEGIN {new_extra_refresh} END;
         CREATE TRIGGER IF NOT EXISTS qso_fts_extra_au AFTER UPDATE ON qso_extra
            WHEN (new.field = 'NOTES' OR old.field = 'NOTES') AND {FTS_ACTIVE}
            BEGIN {old_extra_refresh} {new_extra_refresh} END;
         CREATE TRIGGER IF NOT EXISTS qso_fts_extra_ad AFTER DELETE ON qso_extra
            WHEN old.field = 'NOTES' AND {FTS_ACTIVE}
            BEGIN {old_extra_refresh} END;

         CREATE TABLE IF NOT EXISTS agg_journal_slot (
            journal_id TEXT NOT NULL,
            award TEXT NOT NULL,
            entity TEXT NOT NULL,
            band TEXT NOT NULL,
            mode TEXT NOT NULL,
            year INTEGER NOT NULL,
            worked INTEGER NOT NULL,
            conf_paper INTEGER NOT NULL,
            conf_lotw INTEGER NOT NULL,
            conf_eqsl INTEGER NOT NULL,
            PRIMARY KEY (journal_id, award, entity, band, mode, year)
         ) WITHOUT ROWID;
         CREATE TRIGGER IF NOT EXISTS agg_slot_ai AFTER INSERT ON qso_records
            BEGIN {agg_new} END;
         CREATE TRIGGER IF NOT EXISTS agg_slot_au
            AFTER UPDATE OF journal_id, dxcc, cqz, band, mode, qso_date, qsl_rcvd, lotw_qsl_rcvd,
                eqsl_qsl_rcvd ON qso_records
            BEGIN {agg_new} {agg_old} END;
         CREATE TRIGGER IF NOT EXISTS agg_slot_ad AFTER DELETE ON qso_records
            BEGIN {agg_old} END;

         CREATE TABLE IF NOT EXISTS qso_history (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            action_id INTEGER NOT NULL,
            qso_id INTEGER NOT NULL,
            journal_id TEXT NOT NULL,
            op TEXT NOT NULL CHECK (op IN ('I', 'U', 'D', 'B')),
            before_json TEXT,
            after_json TEXT,
            origin TEXT NOT NULL,
            at_utc INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS idx_qso_history_qso ON qso_history(qso_id, seq);
         CREATE INDEX IF NOT EXISTS idx_qso_history_journal ON qso_history(journal_id, seq);",
    )
}

/// Migracja 12. Wywoływana w transakcji `BEGIN IMMEDIATE` (`init_schema`).
pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    add_column(conn, "chrono_utc", "INTEGER")?;
    add_column(
        conn,
        "tx_id",
        "INTEGER CHECK (tx_id IS NULL OR tx_id BETWEEN 0 AND 9)",
    )?;
    conn.execute(
        &format!(
            "UPDATE qso_records SET chrono_utc = {}",
            chrono_utc_sql("qso_records.qso_date", "qso_records.time_on")
        ),
        [],
    )?;
    let invalid: i64 = conn.query_row(
        "SELECT COUNT(*) FROM qso_records WHERE chrono_utc IS NULL",
        [],
        |r| r.get(0),
    )?;
    if invalid > 0 {
        log::warn!(
            "migration 12: {invalid} QSO without a valid date/time sort at the end of the journal"
        );
    }
    conn.execute_batch(&schema_sql())?;
    conn.execute_batch(&format!(
        "{FTS_INSERT} {FTS_ROW_SELECT};
         INSERT INTO agg_journal_slot {};",
        agg_group_by_sql()
    ))?;
    for index in DROPPED_INDEXES {
        conn.execute_batch(&format!("DROP INDEX IF EXISTS {index};"))?;
    }
    conn.execute_batch("ANALYZE;")
}

fn add_column(conn: &Connection, column: &str, decl: &str) -> rusqlite::Result<()> {
    let exists: bool = conn
        .prepare("SELECT 1 FROM pragma_table_info('qso_records') WHERE name = ?1")?
        .exists([column])?;
    if !exists {
        conn.execute_batch(&format!(
            "ALTER TABLE qso_records ADD COLUMN {column} {decl};"
        ))?;
    }
    Ok(())
}

/// Wycofuje migrację 12 (testy: model „starej binarki” v11 i cykl D-10).
#[cfg(test)]
pub(super) fn rollback(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS qso_chrono_ai; DROP TRIGGER IF EXISTS qso_chrono_au;
         DROP TRIGGER IF EXISTS qso_fts_ai; DROP TRIGGER IF EXISTS qso_fts_au;
         DROP TRIGGER IF EXISTS qso_fts_ad; DROP TRIGGER IF EXISTS qso_fts_extra_ai;
         DROP TRIGGER IF EXISTS qso_fts_extra_au; DROP TRIGGER IF EXISTS qso_fts_extra_ad;
         DROP TRIGGER IF EXISTS agg_slot_ai; DROP TRIGGER IF EXISTS agg_slot_au;
         DROP TRIGGER IF EXISTS agg_slot_ad;
         DROP TABLE IF EXISTS qso_fts; DROP TABLE IF EXISTS fts_control;
         DROP TABLE IF EXISTS agg_journal_slot; DROP TABLE IF EXISTS qso_history;
         DROP INDEX IF EXISTS idx_qso_journal_chrono_utc;
         DROP INDEX IF EXISTS idx_qso_journal_call_chrono_utc;
         ALTER TABLE qso_records DROP COLUMN chrono_utc;
         ALTER TABLE qso_records DROP COLUMN tx_id;",
    )?;
    conn.execute_batch(super::migrations::MIGRATION_10_SQL)?;
    conn.execute_batch(DROPPED_INDEX_DDL)?;
    conn.execute_batch("DELETE FROM schema_version WHERE version = 12;")
}

#[cfg(test)]
#[path = "migration_12_tests.rs"]
mod tests;
