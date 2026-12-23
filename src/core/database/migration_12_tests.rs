// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy Migracji 12 (`v1.5.0` #4): strażnik `EXPLAIN QUERY PLAN`, `chrono_utc`, FTS5,
//! `agg_journal_slot`, PRAGMA, `tx_id`, wolne miejsce i migracja `v11 → v12`. Wyłącznie
//! `:memory:` i `tempdir`.

use super::super::schema::{
    ORDER_CHRONO_ASC, ORDER_CHRONO_DESC, QSO_SQL, chrono_utc, chrono_utc_sql,
};
use super::super::{
    DbHandle, Journal, LogDatabase, MMAP_SIZE_BYTES, READER_CACHE_KIB, WRITER_CACHE_KIB, qsl,
    qso_store::fts_phrase,
};
use super::super::{journal_stream, log_index_sql};
use super::{DROPPED_INDEXES, agg_group_by_sql};
use crate::core::qso::{QsoIssue, QsoRecord};
use std::sync::{Arc, Mutex};

fn qso(journal: &str, call: &str, date: &str, time: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = date.to_string();
    q.time_on = time.to_string();
    q.journal_id = Some(journal.to_string());
    q
}

fn int(db: &LogDatabase, sql: &str) -> i64 {
    db.raw_conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Deterministyczny generator (xorshift64*) dla testów właściwości z ziarnem.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// =============================================================================================
// Strażnik `EXPLAIN QUERY PLAN` (kryterium wyjścia Bramki #4)
// =============================================================================================

/// Oczekiwanie planu: wymagany indeks i czy sortowanie w pamięci jest dopuszczalne (małe
/// zbiory: `GROUP BY` statystyk, lista `id`).
struct PlanRule {
    name: &'static str,
    sql: String,
    index: &'static str,
    temp_allowed: bool,
}

/// Naruszenia planu: `SCAN` tabeli bazowej, sortowanie w pamięci tam, gdzie ma być indeks,
/// albo brak wymaganego indeksu.
fn plan_violations(db: &LogDatabase, rule: &PlanRule) -> Vec<String> {
    let mut stmt = db
        .raw_conn()
        .prepare(&format!("EXPLAIN QUERY PLAN {}", rule.sql))
        .unwrap();
    let nulls = std::iter::repeat_n(rusqlite::types::Null, stmt.parameter_count());
    let plan: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut violations = Vec::new();
    for step in &plan {
        let base_scan = step.starts_with("SCAN ")
            && !step.starts_with("SCAN (subquery")
            && !step.contains("VIRTUAL TABLE INDEX");
        if base_scan {
            violations.push(format!("{}: full scan `{step}`", rule.name));
        }
        if step.contains("USE TEMP B-TREE") && !rule.temp_allowed {
            violations.push(format!("{}: in-memory sort `{step}`", rule.name));
        }
    }
    if !plan.iter().any(|step| step.contains(rule.index)) {
        violations.push(format!(
            "{}: expected `{}`, plan {plan:?}",
            rule.name, rule.index
        ));
    }
    violations
}

/// Dziennik z danymi w dwóch dziennikach i statystykami planisty.
fn populated_db() -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&Journal {
        id: "PORT".into(),
        name: "Portable".into(),
        ..Default::default()
    })
    .unwrap();
    let batch: Vec<QsoRecord> = (0..4000u32)
        .map(|i| {
            let mut q = qso(
                if i % 10 == 0 { "PORT" } else { "DEFAULT" },
                &format!("SP{}A{:03}", i % 10, i % 700),
                &format!("2026{:02}{:02}", 1 + i % 12, 1 + i % 28),
                &format!("{:02}{:02}00", i % 24, i % 60),
            );
            q.band = ["20m", "40m", "15m", "10m"][(i % 4) as usize].to_string();
            q.mode = ["CW", "SSB", "FT8"][(i % 3) as usize].to_string();
            q.dxcc = Some(i % 300);
            q.cqz = Some(1 + i % 40);
            q.country = Some(format!("C{}", i % 300));
            if i % 5 == 0 {
                q.lotw_qsl_rcvd = "Y".into();
            }
            q
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    db.raw_conn().execute_batch("ANALYZE").unwrap();
    db
}

/// Katalog zapytań produkcyjnych objętych strażnikiem (10 kategorii roadmapy i wszystkie
/// zapytania z `ORDER_CHRONO` używane w produkcji).
fn plan_rules() -> Vec<PlanRule> {
    let cols = &QSO_SQL.select_columns;
    let chrono = "idx_qso_journal_chrono_utc";
    let call_chrono = "idx_qso_journal_call_chrono_utc";
    let rule = |name, sql: String, index, temp_allowed| PlanRule {
        name,
        sql,
        index,
        temp_allowed,
    };
    vec![
        // 1. Strona dziennika (qso_store `get_recent/paginated_*_for_journal`, numeracja, keyset).
        rule("journal page", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_DESC} LIMIT ?2"), chrono, false),
        rule("journal page offset", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_DESC} LIMIT ?2 OFFSET ?3"), chrono, false),
        rule("journal keyset", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 AND (chrono_utc, id) < (?2, ?3) ORDER BY {ORDER_CHRONO_DESC} LIMIT 100"), chrono, false),
        rule("journal all asc", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_ASC}"), chrono, false),
        rule("qso numbers", format!("SELECT id, ROW_NUMBER() OVER (ORDER BY {ORDER_CHRONO_ASC}) FROM qso_records WHERE journal_id = ?1"), chrono, false),
        // 2. Poprzednie QSO znaku w dzienniku.
        rule("previous qsos", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 AND callsign = ?2 ORDER BY {ORDER_CHRONO_DESC}"), call_chrono, false),
        // 3. Filtr zaawansowany: zakres dat `chrono_utc` (search.rs).
        rule("advanced date range", format!("SELECT {cols} FROM qso_records WHERE 1=1 AND journal_id = ?1 AND chrono_utc >= ?2 AND chrono_utc <= ?3 AND band IN (?4) ORDER BY {ORDER_CHRONO_DESC}"), chrono, false),
        rule("advanced journal", format!("SELECT {cols} FROM qso_records WHERE 1=1 AND journal_id = ?1 AND lotw_qsl_rcvd = 'Y' ORDER BY {ORDER_CHRONO_DESC}"), chrono, false),
        // 4. Tożsamość QSO.
        rule("has identity", "SELECT 1 FROM qso_records WHERE journal_id = ?1 AND identity_key = ?2 LIMIT 1".into(), "idx_qso_identity_unique", false),
        rule("existing identities", "SELECT callsign, band, mode, submode, qso_date, time_on, freq FROM qso_records WHERE journal_id = ?1".into(), "idx_qso_journal", false),
        // 5. Dopasowanie QSL.
        rule("qsl match", qsl::QSL_CANDIDATES_SQL.to_string(), "idx_qso_qsl_match", false),
        // 6. FTS5 `trigram`.
        rule("fts", "SELECT rowid FROM qso_fts WHERE qso_fts MATCH ?1".into(), "VIRTUAL TABLE INDEX", false),
        // 7. Liczniki dyplomów.
        rule("agg slots", "SELECT entity, SUM(worked) FROM agg_journal_slot WHERE journal_id = ?1 AND award = ?2 GROUP BY entity".into(), "PRIMARY KEY", false),
        // 8. Historia zmian.
        rule("history of qso", "SELECT seq FROM qso_history WHERE qso_id = ?1 ORDER BY seq".into(), "idx_qso_history_qso", false),
        rule("history of journal", "SELECT seq FROM qso_history WHERE journal_id = ?1 AND seq > ?2 ORDER BY seq".into(), "idx_qso_history_journal", false),
        // 9. Wysyłka (upload_selection).
        rule("upload pending", format!("SELECT id, qso_date, time_on FROM qso_records WHERE journal_id = ?1 AND COALESCE(lotw_qsl_sent, 'N') NOT IN ('Y', 'I') ORDER BY {ORDER_CHRONO_ASC}"), chrono, false),
        rule("upload journal", format!("SELECT id, qso_date, time_on FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_ASC}"), chrono, false),
        rule("upload ids", format!("SELECT {cols} FROM qso_records WHERE journal_id = ?1 AND id IN (?2, ?3, ?4) ORDER BY {ORDER_CHRONO_ASC}"), "PRIMARY KEY", true),
        // 10. Dziennik: liczniki, worked-before, znaki SCP, statystyki.
        rule("count journal", "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1".into(), "idx_qso_journal", false),
        rule("worked band mode", "SELECT 1 FROM qso_records WHERE callsign = ?1 AND band = ?2 COLLATE NOCASE AND mode = ?3 COLLATE NOCASE LIMIT 1".into(), "idx_qso_composite", false),
        rule("worked call", "SELECT 1 FROM qso_records WHERE callsign = ?1 LIMIT 1".into(), "idx_qso_composite", false),
        rule("scp calls", "SELECT DISTINCT callsign FROM qso_records WHERE journal_id = ?1 AND callsign IS NOT NULL AND TRIM(callsign) <> ''".into(), call_chrono, false),
        rule("stats dxcc", "SELECT COUNT(DISTINCT dxcc) FROM qso_records WHERE dxcc IS NOT NULL AND dxcc > 0 AND journal_id = ?1".into(), "idx_qso_", false),
        rule("stats band", "SELECT band, COUNT(*) as cnt FROM qso_records WHERE journal_id = ?1 GROUP BY band ORDER BY cnt DESC".into(), "idx_qso_", true),
        rule("stats cqz", "SELECT cqz, COUNT(*) as cnt FROM qso_records WHERE cqz IS NOT NULL AND journal_id = ?1 GROUP BY cqz ORDER BY cnt DESC LIMIT ?2".into(), "idx_qso_", true),
        // 11. `LogIndex` (`v1.5.0` #5, 5B.1): wąski strumień, delty i strona po `id`, tekst.
        rule("log index stream", log_index_sql::index_rows_sql(), chrono, false),
        rule("log index rows by id", log_index_sql::index_rows_by_ids_sql(3), "PRIMARY KEY", false),
        rule("page rows by id", log_index_sql::qsos_by_ids_sql(3), "PRIMARY KEY", false),
        rule("quick text like", log_index_sql::like_ids_sql(&["name", "qth", "comment"]), "idx_qso_journal", false),
        rule("advanced text like", log_index_sql::like_ids_sql(&["callsign", "name", "comment"]), "idx_qso_journal", false),
        rule("partial date text", log_index_sql::date_text_ids_sql(true, true), "idx_qso_journal", false),
        rule("fts column filter", log_index_sql::FTS_IDS_SQL.to_string(), "VIRTUAL TABLE INDEX", false),
        // 12. 5B.2: strumień dziennika (eksporty, dyplomy, kolejka QSL), sesja zawodów, pola `qso_extra`.
        rule("journal stream newest first", journal_stream::journal_qsos_sql(true), chrono, false),
        rule("journal stream oldest first", journal_stream::journal_qsos_sql(false), chrono, false),
        rule("awards narrow stream", journal_stream::award_rows_sql(), chrono, false),
        rule("contest session window", journal_stream::chrono_window_sql(), chrono, false),
        rule("contest session null chrono", journal_stream::chrono_null_sql(), chrono, false),
        rule("journal extra fields", journal_stream::JOURNAL_EXTRAS_SQL.to_string(), "idx_qso_journal", true),
        // 13. 6B.2: widoki dyplomów z `agg_journal_slot` (Challenge, 5B, macierz, Marathon).
        rule("award view slots", crate::core::database::award_slots::AWARD_SLOTS_SQL.to_string(), "PRIMARY KEY", false),
        // `v1.6.0` #1 (1C.1): liczniki do oceny spotów.
        rule("needed slots", crate::core::database::award_slots::NEEDED_SLOTS_SQL.to_string(), "PRIMARY KEY", false),
        rule("needed stations", crate::core::database::award_slots::NEEDED_STATIONS_SQL.to_string(), "idx_qso_journal", false),
        rule("award view years", crate::core::database::award_slots::AWARD_YEARS_SQL.to_string(), "PRIMARY KEY", true),
        rule("marathon distinct entities", crate::core::database::award_slots::MARATHON_SQL.to_string(), "PRIMARY KEY", true),
    ]
    .into_iter()
    .chain(advanced_7b2_rules())
    .collect()
}

/// `v1.5.0` #7 (7B.2): filtr zaawansowany (FTS ≥ 3 znaki, `LIKE` krótszy) jako pełna lista,
/// strona `LIMIT/OFFSET` i keyset REST API v1 (część z datą i ogon `chrono_utc IS NULL`).
/// Zero `SCAN qso_records`: FTS — klucz główny po `rowid` z `qso_fts` (sortowanie strony
/// w pamięci dozwolone, wynik ograniczony frazą) albo indeks dziennika przy keyset.
fn advanced_7b2_rules() -> Vec<PlanRule> {
    use crate::core::database::AdvancedQsoFilter;
    use crate::core::database::search::{
        advanced_conditions, advanced_list_sql, page_after_sql, page_null_tail_sql, page_offset_sql,
    };
    let chrono = "idx_qso_journal_chrono_utc";
    let filter = |text: Option<&str>, band: bool| AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        callsign_query: text.map(str::to_string),
        bands: if band { vec!["20m".into()] } else { Vec::new() },
        ..Default::default()
    };
    let mut rules = Vec::new();
    for (label, f, fts) in [
        ("journal", filter(None, false), false),
        ("fts", filter(Some("SP6A"), false), true),
        ("fts band", filter(Some("SP6A"), true), true),
        ("like short", filter(Some("SP"), true), false),
    ] {
        let (conditions, values) = advanced_conditions(&f);
        // `10B.1b`: ta sama lista co eksport strumieniowy filtra (`for_each_filtered_qso`).
        let list = advanced_list_sql(&conditions);
        let (index, temp) = if fts {
            ("INTEGER PRIMARY KEY", true)
        } else {
            (chrono, false)
        };
        rules.push(PlanRule {
            name: leak(format!("7B.2 {label} list")),
            sql: list,
            index,
            temp_allowed: temp,
        });
        rules.push(PlanRule {
            name: leak(format!("7B.2 {label} offset page")),
            sql: page_offset_sql(&conditions, values.len()),
            index,
            temp_allowed: temp,
        });
        rules.push(PlanRule {
            name: leak(format!("7B.2 {label} keyset")),
            sql: page_after_sql(&conditions, values.len()),
            index: chrono,
            temp_allowed: false,
        });
        rules.push(PlanRule {
            name: leak(format!("7B.2 {label} null tail")),
            sql: page_null_tail_sql(&conditions, values.len()),
            index: chrono,
            temp_allowed: false,
        });
    }
    rules
}

fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

#[test]
fn v150_m12_explain_query_plan_guard() {
    let db = populated_db();
    let violations: Vec<String> = plan_rules()
        .iter()
        .flat_map(|rule| plan_violations(&db, rule))
        .collect();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Kompletność katalogu: każde zapytanie z `ORDER_CHRONO` w kodzie bazy jest objęte
/// strażnikiem albo nie ma wywołującego w kodzie produkcyjnym.
#[test]
fn v150_m12_every_chrono_query_is_covered_by_the_plan_guard() {
    let sources = [
        ("qso_store.rs", include_str!("qso_store.rs")),
        ("search.rs", include_str!("search.rs")),
        ("upload_selection.rs", include_str!("upload_selection.rs")),
        ("log_index_sql.rs", include_str!("log_index_sql.rs")),
        ("journal_stream.rs", include_str!("journal_stream.rs")),
    ];
    let count = |text: &str| {
        text.matches("ORDER BY {ORDER_CHRONO").count()
            + text.matches("push_str(ORDER_CHRONO").count()
    };
    let found: Vec<(&str, usize)> = sources.iter().map(|(n, t)| (*n, count(t))).collect();
    // qso_store: 5 dziennika (strona ×2, wszystkie, poprzednie, numeracja) + 4 bez dziennika
    // (tylko testy: `find_previous_qsos`, `get_recent_qsos`, `get_qsos_paginated`,
    // `get_all_qsos`); search: filtr zaawansowany — lista, strona `OFFSET` i keyset (`v1.5.0`
    // #7; ogon `chrono_utc IS NULL` sortuje `id DESC`); upload_selection: 3.
    assert_eq!(
        found,
        [
            ("qso_store.rs", 9),
            ("search.rs", 3),
            ("upload_selection.rs", 3),
            ("log_index_sql.rs", 1),
            ("journal_stream.rs", 2)
        ],
        "a new ORDER_CHRONO query needs a rule in plan_rules()"
    );
}

#[test]
fn v150_m12_plan_guard_detects_scans_and_in_memory_sorts() {
    let db = populated_db();
    let bad = PlanRule {
        name: "band scan",
        sql: "SELECT id FROM qso_records WHERE band = '20m' ORDER BY qso_date".into(),
        index: "idx_qso_journal_chrono_utc",
        temp_allowed: false,
    };
    let violations = plan_violations(&db, &bad);
    assert!(
        violations.iter().any(|v| v.contains("full scan")),
        "{violations:?}"
    );
    assert!(
        violations.iter().any(|v| v.contains("in-memory sort")),
        "{violations:?}"
    );
    assert!(
        violations.iter().any(|v| v.contains("expected")),
        "{violations:?}"
    );
}

#[test]
fn v150_m12_dropped_indexes_are_gone_and_kept_indexes_stay() {
    let db = LogDatabase::open_in_memory().unwrap();
    let indexes: Vec<String> = db
        .raw_conn()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'qso_records' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        indexes,
        [
            "idx_qso_composite",
            "idx_qso_dxcc",
            "idx_qso_identity_unique",
            "idx_qso_journal_call_chrono_utc",
            "idx_qso_journal_chrono_utc",
            "idx_qso_qsl_match",
        ]
    );
    assert_eq!(DROPPED_INDEXES.len(), 14);
}

// =============================================================================================
// `chrono_utc` (O1–O3)
// =============================================================================================

const CHRONO_CORPUS: &[(&str, &str)] = &[
    ("20261210", "1234"),
    ("20261210", "123456"),
    ("2026-12-10", "12:34"),
    ("2026-12-10", "12:34:56"),
    ("20240229", "0000"),
    ("20230229", "0000"),
    ("20260230", "1200"),
    ("20261301", "1200"),
    ("20261200", "1200"),
    ("19691231", "235959"),
    ("00000101", "0000"),
    ("99991231", "235959"),
    ("20261210", "2400"),
    ("20261210", "1260"),
    ("20261210", "123460"),
    ("20261210", "12"),
    ("20261210", "12345"),
    ("20261210", ""),
    ("", "1200"),
    ("2026121", "1200"),
    ("202612100", "1200"),
    ("2026/12/10", "1200"),
    ("2026121x", "1200"),
    ("20261210", "12a4"),
    ("２０２６１２１０", "1200"),
];

#[test]
fn v150_m12_chrono_utc_sql_and_rust_agree_on_every_format() {
    let db = LogDatabase::open_in_memory().unwrap();
    for (date, time) in CHRONO_CORPUS {
        let sql: Option<i64> = db
            .raw_conn()
            .query_row(
                &format!("SELECT {}", chrono_utc_sql("?1", "?2")),
                [date, time],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sql, chrono_utc(date, time), "{date:?} {time:?}");
    }
    assert_eq!(chrono_utc("20261210", "1234"), Some(1_796_906_040));
    assert_eq!(chrono_utc("20261210", "123456"), Some(1_796_906_096));
    assert_eq!(
        chrono_utc("20260230", "1200"),
        None,
        "no silent normalisation"
    );
    assert_eq!(
        chrono_utc("20261210", "1234"),
        crate::core::qso::utc_epoch_seconds("20261210", "1234")
    );
}

#[test]
fn v150_m12_every_write_path_keeps_chrono_utc_exact() {
    assert!(QSO_SQL.insert.contains("chrono_utc"));
    assert!(QSO_SQL.insert_with_id.contains("chrono_utc"));
    assert!(QSO_SQL.update.contains("chrono_utc"));
    assert!(QSO_SQL.update_scoped.contains("chrono_utc"));
    let db = LogDatabase::open_in_memory().unwrap();
    let id = db
        .insert_qso(&qso("DEFAULT", "SP1AAA", "20261210", "1234"))
        .unwrap();
    let stored = |db: &LogDatabase| -> Option<i64> {
        db.raw_conn()
            .query_row(
                "SELECT chrono_utc FROM qso_records WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(stored(&db), chrono_utc("20261210", "1234"));
    // Surowy SQL omijający `QSO_SQL` jest poprawiany triggerem.
    db.raw_conn()
        .execute(
            "UPDATE qso_records SET qso_date = '2025-01-02', time_on = '0102' WHERE id = ?1",
            [id],
        )
        .unwrap();
    assert_eq!(stored(&db), chrono_utc("20250102", "0102"));
    db.raw_conn()
        .execute("UPDATE qso_records SET chrono_utc = 7 WHERE id = ?1", [id])
        .unwrap();
    assert_eq!(
        stored(&db),
        chrono_utc("20250102", "0102"),
        "a wrong value is repaired"
    );
    db.raw_conn()
        .execute(
            "INSERT INTO qso_records (callsign, band, mode, qso_date, time_on, rst_sent, rst_rcvd) \
             VALUES ('SP2BBB', '40m', 'SSB', '20240229', '2359', '59', '59')",
            [],
        )
        .unwrap();
    let raw: Option<i64> = db
        .raw_conn()
        .query_row(
            "SELECT chrono_utc FROM qso_records WHERE callsign = 'SP2BBB'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, chrono_utc("20240229", "2359"));
}

#[test]
fn v150_m12_order_is_chronological_with_invalid_dates_last_and_matches_chrono_key() {
    let db = LogDatabase::open_in_memory().unwrap();
    for (call, date, time) in [
        ("SP1A", "20261210", "1200"),
        ("SP2B", "20261209", "235959"),
        ("SP3C", "20260230", "1200"),
        ("SP4D", "2026-12-10", "12:00:01"),
        ("SP5E", "20261210", "1200"),
    ] {
        db.insert_qso(&qso("DEFAULT", call, date, time)).unwrap();
    }
    let desc: Vec<String> = db
        .get_recent_qsos_for_journal("DEFAULT", 10)
        .unwrap()
        .into_iter()
        .map(|q| q.callsign)
        .collect();
    assert_eq!(desc, ["SP4D", "SP5E", "SP1A", "SP2B", "SP3C"]);
    let mut by_key = db.get_all_qsos_for_journal("DEFAULT").unwrap();
    by_key.reverse();
    by_key.sort_by_key(|q| std::cmp::Reverse(super::super::schema::chrono_key(q)));
    let rust: Vec<String> = by_key.into_iter().map(|q| q.callsign).collect();
    assert_eq!(rust, desc, "chrono_key orders like ORDER_CHRONO_DESC");
}

// =============================================================================================
// FTS5 `trigram` (O4, O5)
// =============================================================================================

fn fts_ids(db: &LogDatabase, text: &str) -> Vec<i64> {
    let mut ids = db.fts_match_ids(text).unwrap();
    ids.sort_unstable();
    ids
}

#[test]
fn v150_m12_fts_finds_every_indexed_field_case_insensitively() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut q = qso("DEFAULT", "SP6INA", "20261210", "1200");
    q.name = Some("Mariusz".into());
    q.qth = Some("Wrocław".into());
    q.comment = Some("tnx fer fb qso".into());
    q.iota = Some("EU-047".into());
    q.sota_ref = Some("SP/SI-001".into());
    q.pota_ref = Some("SP-0012".into());
    q.extra_fields = vec![("NOTES".into(), "kontest SPDX".into())];
    let id = db.insert_qso(&q).unwrap();
    db.insert_qso(&qso("DEFAULT", "DL1ABC", "20261210", "1201"))
        .unwrap();
    for text in [
        "p6i", "MARIUSZ", "rocł", "fer fb", "eu-047", "si-001", "SP-0012", "spdx",
    ] {
        assert_eq!(fts_ids(&db, text), [id], "{text}");
    }
    assert!(
        fts_ids(&db, "ab").is_empty(),
        "under 3 characters: no trigram"
    );
}

#[test]
fn v150_m12_fts_phrase_escapes_query_syntax() {
    assert_eq!(fts_phrase("  SP6INA/P "), Some("\"SP6INA/P\"".to_string()));
    assert_eq!(
        fts_phrase("say \"hi\""),
        Some("\"say \"\"hi\"\"\"".to_string())
    );
    assert_eq!(fts_phrase("ab"), None);
    let db = LogDatabase::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (call, comment) in [
        ("SP6INA/P", "portable"),
        ("SP9XYZ", "said \"hello\" OR NOT"),
        ("SP8ABC", "CQ*TEST (x) ^start: col"),
    ] {
        let mut q = qso("DEFAULT", call, "20261210", "1200");
        q.comment = Some(comment.into());
        q.time_on = format!("12{:02}", ids.len());
        ids.push(db.insert_qso(&q).unwrap());
    }
    assert_eq!(fts_ids(&db, "SP6INA/P"), [ids[0]]);
    assert_eq!(fts_ids(&db, "6INA/"), [ids[0]]);
    assert_eq!(fts_ids(&db, "\"hello\""), [ids[1]]);
    assert_eq!(fts_ids(&db, "OR NOT"), [ids[1]]);
    assert_eq!(fts_ids(&db, "CQ*TEST"), [ids[2]]);
    assert_eq!(fts_ids(&db, "(x) ^start:"), [ids[2]]);
    assert_eq!(fts_ids(&db, "-0012"), Vec::<i64>::new());
}

#[test]
fn v150_m12_fts_follows_updates_and_deletes_without_orphans() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut q = qso("DEFAULT", "SP1OLD", "20261210", "1200");
    q.extra_fields = vec![("NOTES".into(), "first note".into())];
    let id = db.insert_qso(&q).unwrap();
    assert_eq!(fts_ids(&db, "first note"), [id]);

    let mut changed = db.get_qso_by_id(id).unwrap().unwrap();
    changed.callsign = "SP1NEW".into();
    changed.extra_fields = vec![("NOTES".into(), "second note".into())];
    db.update_qso(id, &changed).unwrap();
    assert_eq!(fts_ids(&db, "SP1OLD"), Vec::<i64>::new());
    assert_eq!(fts_ids(&db, "first note"), Vec::<i64>::new());
    assert_eq!(fts_ids(&db, "SP1NEW"), [id]);
    assert_eq!(fts_ids(&db, "second note"), [id]);

    // Usunięcie QSO z `NOTES`: kaskada `qso_extra` nie zostawia wiersza w `qso_fts`.
    db.delete_qso(id).unwrap();
    assert_eq!(int(&db, "SELECT COUNT(*) FROM qso_extra"), 0);
    assert_eq!(fts_ids(&db, "SP1NEW"), Vec::<i64>::new());
    assert_eq!(fts_ids(&db, "second note"), Vec::<i64>::new());
    assert_eq!(
        int(&db, "SELECT COUNT(*) FROM qso_fts"),
        0,
        "no orphan FTS rows"
    );
}

#[test]
fn v150_m12_batch_import_indexes_notes_and_a_failed_batch_leaves_fts_clean() {
    let db = LogDatabase::open_in_memory().unwrap();
    let batch: Vec<QsoRecord> = (0..3)
        .map(|i| {
            let mut q = qso(
                "DEFAULT",
                &format!("SP{i}BAT"),
                "20261210",
                &format!("12{i:02}"),
            );
            q.extra_fields = vec![("NOTES".into(), format!("batch note {i}"))];
            q
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    assert_eq!(fts_ids(&db, "batch note").len(), 3);
    assert_eq!(fts_ids(&db, "SP2BAT").len(), 1);
    assert_eq!(int(&db, "SELECT suspended FROM fts_control"), 0);

    let fts_before = int(&db, "SELECT COUNT(*) FROM qso_fts");
    let mut failing = vec![qso("DEFAULT", "SP7NEW", "20261211", "0800")];
    failing.push(batch[0].clone()); // ta sama tożsamość → UNIQUE, wycofanie całej partii
    failing[0].extra_fields = vec![("NOTES".into(), "rolled back".into())];
    assert!(db.batch_insert_qsos(&failing).is_err());
    assert_eq!(
        int(&db, "SELECT suspended FROM fts_control"),
        0,
        "flag restored"
    );
    assert_eq!(int(&db, "SELECT COUNT(*) FROM qso_fts"), fts_before);
    assert_eq!(fts_ids(&db, "rolled back"), Vec::<i64>::new());
    assert_eq!(fts_ids(&db, "SP7NEW"), Vec::<i64>::new());
}

#[test]
fn v150_m12_readers_never_see_the_suspended_flag() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let db = LogDatabase::open(&path).unwrap();
    let writer = db.raw_conn();
    writer
        .execute_batch("BEGIN IMMEDIATE; UPDATE fts_control SET suspended = 1;")
        .unwrap();
    let reader = LogDatabase::open_reader(&path).unwrap();
    assert_eq!(int(&reader, "SELECT suspended FROM fts_control"), 0);
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(int(&db, "SELECT suspended FROM fts_control"), 0);
}

// =============================================================================================
// `agg_journal_slot` (O6, O7) — test różnicowy vs `GROUP BY` (roadmapa v3 §5.7)
// =============================================================================================

fn slots(
    db: &LogDatabase,
    sql: &str,
) -> Vec<(
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
)> {
    db.raw_conn()
        .prepare(&format!("SELECT * FROM ({sql}) ORDER BY 1, 2, 3, 4, 5, 6"))
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn assert_agg_matches_group_by(db: &LogDatabase, step: &str) {
    let maintained = slots(db, "SELECT * FROM agg_journal_slot");
    let rebuilt = slots(db, &agg_group_by_sql());
    assert_eq!(
        maintained, rebuilt,
        "agg_journal_slot != GROUP BY after {step}"
    );
}

fn random_qso(rng: &mut Rng, journal: &str, n: u64) -> QsoRecord {
    let mut q = qso(
        journal,
        &format!("SP{}R{}", rng.below(10), n),
        &format!(
            "20{:02}{:02}{:02}",
            24 + rng.below(3),
            1 + rng.below(12),
            1 + rng.below(28)
        ),
        &format!("{:02}{:02}", rng.below(24), rng.below(60)),
    );
    q.band = ["20m", "40m", "20M", "6m"][rng.below(4) as usize].to_string();
    q.mode = ["CW", "ssb", "FT8"][rng.below(3) as usize].to_string();
    q.dxcc = [None, Some(0), Some(230), Some(291), Some(339)][rng.below(5) as usize];
    q.cqz = [None, Some(0), Some(14), Some(40), Some(41)][rng.below(5) as usize];
    q.qsl_rcvd = ["N", "Y", "y", "V"][rng.below(4) as usize].to_string();
    q.lotw_qsl_rcvd = ["N", "Y"][rng.below(2) as usize].to_string();
    q.eqsl_qsl_rcvd = ["N", "Y", "V"][rng.below(3) as usize].to_string();
    q
}

#[test]
fn v150_m12_agg_journal_slot_equals_group_by_after_random_operations() {
    for seed in [0x5EED_0001_u64, 0x5EED_0002, 0xC0FF_EE00] {
        let db = LogDatabase::open_in_memory().unwrap();
        db.create_journal(&Journal {
            id: "PORT".into(),
            name: "Portable".into(),
            ..Default::default()
        })
        .unwrap();
        let mut rng = Rng(seed);
        let mut ids: Vec<i64> = Vec::new();
        for n in 0..400u64 {
            let journal = if rng.below(4) == 0 { "PORT" } else { "DEFAULT" };
            match rng.below(6) {
                0..=2 => {
                    if let Ok(id) = db.insert_qso(&random_qso(&mut rng, journal, n)) {
                        ids.push(id);
                    }
                }
                3 if !ids.is_empty() => {
                    let id = ids[rng.below(ids.len() as u64) as usize];
                    let mut changed = random_qso(&mut rng, journal, n);
                    changed.id = Some(id);
                    let _ = db.update_qso(id, &changed);
                }
                4 if !ids.is_empty() => {
                    let id = ids.swap_remove(rng.below(ids.len() as u64) as usize);
                    db.delete_qso(id).unwrap();
                }
                _ => {
                    let batch: Vec<QsoRecord> = (0..5)
                        .map(|k| random_qso(&mut rng, journal, n * 10 + k))
                        .collect();
                    let _ = db.batch_insert_qsos(&batch);
                    ids = db
                        .get_all_qsos_for_journal("DEFAULT")
                        .unwrap()
                        .into_iter()
                        .chain(db.get_all_qsos_for_journal("PORT").unwrap())
                        .filter_map(|q| q.id)
                        .collect();
                }
            }
        }
        assert_agg_matches_group_by(&db, &format!("seed {seed:#x}"));
        // Potwierdzenia QSL (qsl.rs) i przeniesienie dziennika przy jego usunięciu.
        db.raw_conn()
            .execute(
                "UPDATE qso_records SET lotw_qsl_rcvd = 'Y' WHERE id % 3 = 0",
                [],
            )
            .unwrap();
        assert_agg_matches_group_by(&db, "QSL confirmations");
        db.set_active_journal("DEFAULT").unwrap();
        db.delete_journal("PORT").unwrap();
        assert_agg_matches_group_by(&db, "journal removal");
        assert!(
            slots(&db, "SELECT * FROM agg_journal_slot")
                .iter()
                .all(|s| s.6 > 0),
            "no zero rows"
        );
        assert_eq!(
            int(
                &db,
                "SELECT COUNT(*) FROM agg_journal_slot WHERE award NOT IN ('DXCC', 'WAZ')"
            ),
            0
        );
    }
}

#[test]
fn v150_m12_agg_slots_agree_with_the_awards_engine() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut rng = Rng(0xA11_0D5);
    for n in 0..300 {
        let _ = db.insert_qso(&random_qso(&mut rng, "DEFAULT", n));
    }
    let qsos = db.get_all_qsos_for_journal("DEFAULT").unwrap();
    let mut engine = crate::core::awards::AwardsEngine::new();
    engine.rebuild_for_journal("DEFAULT", &qsos);
    let entities = |award: &str, confirmed: bool| -> std::collections::HashSet<u32> {
        let filter = if confirmed {
            "AND conf_paper + conf_lotw > 0"
        } else {
            ""
        };
        db.raw_conn()
            .prepare(&format!(
                "SELECT DISTINCT entity FROM agg_journal_slot WHERE journal_id = 'DEFAULT' AND award = ?1 {filter}"
            ))
            .unwrap()
            .query_map([award], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|e| e.unwrap().parse().unwrap())
            .collect()
    };
    // `A-LOW-02`: triggery liczą też `DXCC = 0` (brak podmiotu); pomija go silnik i każdy odczyt
    // w `award_slots.rs`, więc poza `0` zbiory są identyczne.
    let dxcc = |confirmed: bool| {
        let mut stored = entities("DXCC", confirmed);
        assert!(stored.remove(&0), "the triggers still count DXCC 0");
        stored
    };
    assert_eq!(dxcc(false), engine.worked_dxcc_all().to_set());
    assert_eq!(dxcc(true), engine.confirmed_dxcc().to_set());
    assert_eq!(entities("WAZ", false), engine.worked_waz().to_set());
    assert_eq!(entities("WAZ", true), engine.confirmed_waz().to_set());
}

// =============================================================================================
// PRAGMA (O12), `tx_id` (O10), wolne miejsce (O14)
// =============================================================================================

fn pragma(db: &LogDatabase, name: &str) -> i64 {
    int(db, &format!("PRAGMA {name}"))
}

#[test]
fn v150_m12_writer_and_reader_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let writer = LogDatabase::open(&path).unwrap();
    assert_eq!(pragma(&writer, "cache_size"), WRITER_CACHE_KIB);
    assert_eq!(pragma(&writer, "query_only"), 0);
    let reader = LogDatabase::open_reader(&path).unwrap();
    assert_eq!(pragma(&reader, "cache_size"), READER_CACHE_KIB);
    assert!(reader.is_query_only());
    if cfg!(any(target_os = "linux", target_os = "windows")) {
        assert_eq!(pragma(&writer, "mmap_size"), MMAP_SIZE_BYTES);
        assert_eq!(pragma(&reader, "mmap_size"), MMAP_SIZE_BYTES);
    }
    // `optimize` przed zamknięciem nie działa na połączeniach `query_only`.
    reader.optimize_before_close();
    LogDatabase::closed_placeholder()
        .unwrap()
        .optimize_before_close();
    writer.optimize_before_close();
    let handle = DbHandle::new(Arc::new(Mutex::new(writer)));
    handle
        .write_blocking(|db| db.insert_qso(&qso("DEFAULT", "SP1AAA", "20261210", "1200")))
        .unwrap();
    assert!(handle.shutdown(std::time::Duration::from_secs(2)));
}

#[test]
fn v150_m12_tx_id_is_optional_in_json_adif_and_validated() {
    let mut q = qso("DEFAULT", "SP1AAA", "20261210", "1200");
    let json = serde_json::to_string(&q).unwrap();
    assert!(
        !json.contains("tx_id"),
        "REST API v1 unchanged without a transmitter ID"
    );
    let back: QsoRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(back.tx_id, None);
    q.tx_id = Some(1);
    assert!(serde_json::to_string(&q).unwrap().contains("\"tx_id\":1"));

    let adif = crate::core::adif::export_adif(&[q.clone()], "SPLogbook", "SP6INA");
    assert!(adif.contains("<APP_SPLOGBOOK_TX_ID:1>1"), "{adif}");
    let parsed = crate::core::adif::parse_adif(&adif);
    assert_eq!(parsed[0].tx_id, Some(1));
    let odd = crate::core::adif::parse_adif(
        "<CALL:6>SP1AAA<QSO_DATE:8>20261210<TIME_ON:4>1200<BAND:3>20m<MODE:2>CW<APP_SPLOGBOOK_TX_ID:2>12<EOR>",
    );
    assert_eq!(odd[0].tx_id, None);
    assert!(
        odd[0]
            .extra_fields
            .iter()
            .any(|(k, v)| k == "APP_SPLOGBOOK_TX_ID" && v == "12")
    );

    q.tx_id = Some(10);
    assert_eq!(q.validate(), Err(QsoIssue::TxId(10)));
    let db = LogDatabase::open_in_memory().unwrap();
    assert!(db.insert_qso(&q).is_err(), "CHECK (tx_id BETWEEN 0 AND 9)");
    q.tx_id = Some(1);
    let id = db.insert_qso(&q).unwrap();
    assert_eq!(db.get_qso_by_id(id).unwrap().unwrap().tx_id, Some(1));
}

#[test]
fn v150_m12_free_space_decision() {
    let dir = std::path::Path::new("/data");
    let err = LogDatabase::check_free_space(dir, 1000, Ok(Some(999))).unwrap_err();
    assert!(err.to_string().contains("not enough free space"), "{err}");
    assert!(LogDatabase::check_free_space(dir, 1000, Ok(Some(1000))).is_ok());
    assert!(LogDatabase::check_free_space(dir, 1000, Ok(None)).is_ok());
    assert!(LogDatabase::check_free_space(dir, 1000, Err(std::io::Error::other("x"))).is_ok());
}

/// `10B.1a` (`A-LOW-03`): pomiar wolnego miejsca przed migracją rozwiązuje dowiązanie do
/// pliku bazy (WAL powstaje obok celu dowiązania) i osobno sprawdza wolumen kopii
/// przedmigracyjnej, gdy ta leży gdzie indziej (katalog obok dowiązania).
#[cfg(unix)]
#[test]
fn a_low_03_free_space_checks_follow_the_symlink_and_the_copy_volume() {
    let real = tempfile::tempdir().unwrap();
    let link = tempfile::tempdir().unwrap();
    let target = real.path().join("log.db");
    std::fs::write(&target, b"db").unwrap();
    let db_path = link.path().join("log.db");
    std::os::unix::fs::symlink(&target, &db_path).unwrap();
    let real_dir = std::fs::canonicalize(real.path()).unwrap();
    let link_dir = std::fs::canonicalize(link.path()).unwrap();

    // Bez katalogu kopii: najbliższy istniejący katalog na jej drodze to katalog dowiązania.
    assert_eq!(
        LogDatabase::migration_space_checks(&db_path, 100),
        vec![(real_dir.clone(), 200), (link_dir.clone(), 100)]
    );
    let copies = link.path().join("backups").join("pre-migration");
    std::fs::create_dir_all(&copies).unwrap();
    assert_eq!(
        LogDatabase::migration_space_checks(&db_path, 100),
        vec![
            (real_dir.clone(), 200),
            (std::fs::canonicalize(&copies).unwrap(), 100)
        ]
    );
    // Zwykły plik bazy, kopia w tym samym katalogu: jedno sprawdzenie (2×), jak dotąd.
    assert_eq!(
        LogDatabase::migration_space_checks(&target, 100),
        vec![(real_dir, 200)]
    );
}

// =============================================================================================
// Migracja v11 → v12 (O13, O14)
// =============================================================================================

#[test]
fn v150_m12_migration_from_v11_fills_every_part_and_keeps_a_pre_migration_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    {
        let db = LogDatabase::open(&path).unwrap();
        let mut a = qso("DEFAULT", "SP1AAA", "20261210", "1200");
        a.dxcc = Some(269);
        a.cqz = Some(15);
        a.lotw_qsl_rcvd = "Y".into();
        a.extra_fields = vec![("NOTES".into(), "legacy note".into())];
        db.insert_qso(&a).unwrap();
        db.insert_qso(&qso("DEFAULT", "SP2BAD", "20260230", "1200"))
            .unwrap();
        LogDatabase::rollback_migration_12(db.raw_conn()).unwrap();
    }
    assert_eq!(
        crate::core::database::schema_rollback::read_schema_version(&path).unwrap(),
        Some(11)
    );
    let db = LogDatabase::open(&path).unwrap();
    assert_eq!(db.current_schema_version().unwrap(), 12);
    let copies: Vec<_> = std::fs::read_dir(super::super::pre_migration_backup_dir(&path))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        copies
            .iter()
            .any(|n| n.contains("_pre_migration_v11_to_v12_")),
        "{copies:?}"
    );
    assert_eq!(
        int(
            &db,
            "SELECT COUNT(*) FROM qso_records WHERE chrono_utc IS NULL"
        ),
        1
    );
    assert_eq!(
        int(
            &db,
            "SELECT chrono_utc FROM qso_records WHERE callsign = 'SP1AAA'"
        ),
        chrono_utc("20261210", "1200").unwrap()
    );
    assert_eq!(fts_ids(&db, "legacy note").len(), 1);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM qso_fts"), 2);
    assert_agg_matches_group_by(&db, "migration 12");
    assert_eq!(int(&db, "SELECT COUNT(*) FROM agg_journal_slot"), 2);
    for index in DROPPED_INDEXES {
        assert_eq!(
            int(
                &db,
                &format!("SELECT COUNT(*) FROM sqlite_master WHERE name = '{index}'")
            ),
            0
        );
    }
}

/// Opt-in pomiar migracji `v11 → v12` (`SPLOG_RUN_M12_MIGRATION_PERF=1`, rozmiary w
/// `SPLOG_M12_SIZES`, np. `200000,500000`): czas otwarcia z kopią przedmigracyjną i migracją,
/// szczyt pliku `-wal` (próbkowanie co 10 ms) i `RssAnon` przed i po (Linux). Bez opt-in test
/// jest jawnie niewykonanym fixture'em.
#[test]
fn v150_m12_opt_in_migration_measurement() {
    if std::env::var("SPLOG_RUN_M12_MIGRATION_PERF").as_deref() != Ok("1") {
        eprintln!(
            "SKIPPED (opt-in): SPLOG_RUN_M12_MIGRATION_PERF=1 runs the v11 -> v12 measurement"
        );
        return;
    }
    let sizes: Vec<u32> = std::env::var("SPLOG_M12_SIZES")
        .unwrap_or_else(|_| "200000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let rss_anon = || -> Option<u64> {
        std::fs::read_to_string("/proc/self/status")
            .ok()?
            .lines()
            .find(|l| l.starts_with("RssAnon:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    for n in sizes {
        let dir =
            tempfile::tempdir_in(std::env::var("TMPDIR").unwrap_or_else(|_| ".".into())).unwrap();
        let path = dir.path().join("log.db");
        {
            let db = LogDatabase::open(&path).unwrap();
            for chunk in (0..n).collect::<Vec<_>>().chunks(20_000) {
                let batch: Vec<QsoRecord> = chunk
                    .iter()
                    .map(|i| {
                        let mut q = qso(
                            "DEFAULT",
                            &format!("SP{}P{i}", i % 10),
                            &format!("20{:02}{:02}{:02}", 10 + i % 16, 1 + i % 12, 1 + i % 28),
                            &format!("{:02}{:02}{:02}", i % 24, i % 60, i % 60),
                        );
                        q.dxcc = Some(i % 340);
                        q.cqz = Some(1 + i % 40);
                        q.name = Some("Operator Name".into());
                        q.qth = Some("Some City".into());
                        q.comment = Some("tnx qso 73".into());
                        q
                    })
                    .collect();
                db.batch_insert_qsos(&batch).unwrap();
            }
            LogDatabase::rollback_migration_12(db.raw_conn()).unwrap();
            db.raw_conn()
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
                .unwrap();
        }
        let size_mb = std::fs::metadata(&path).unwrap().len() / 1_000_000;
        let wal = path.with_file_name("log.db-wal");
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peak = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sampler = {
            let (stop, peak, wal) = (Arc::clone(&stop), Arc::clone(&peak), wal.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let len = std::fs::metadata(&wal).map_or(0, |m| m.len());
                    peak.fetch_max(len, std::sync::atomic::Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            })
        };
        let rss_before = rss_anon();
        let started = std::time::Instant::now();
        let db = LogDatabase::open(&path).unwrap();
        let elapsed = started.elapsed();
        let rss_after = rss_anon();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        sampler.join().unwrap();
        assert_eq!(db.current_schema_version().unwrap(), 12);
        println!(
            "M12 {n} QSO: db {size_mb} MB, open+backup+migration {elapsed:?}, WAL peak {} MB, \
             RssAnon {rss_before:?} kB -> {rss_after:?} kB, final {} MB",
            peak.load(std::sync::atomic::Ordering::Relaxed) / 1_000_000,
            std::fs::metadata(&path).unwrap().len() / 1_000_000,
        );
    }
}
