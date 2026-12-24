// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #5 (5B.1): testy różnicowe stara ścieżka `Vec<QsoRecord>` vs `LogIndex`
//! (roadmapa v3 §5.7). Wyrocznią jest kopia logiki dawnego bufora GUI (szybki filtr,
//! drill-down, sortowanie — `tests/support/log_view_oracle.rs`, przeniesiona tam w `v1.5.0`
//! #10, 10B.1, O2, po usunięciu ścieżki awaryjnej z `src/`), paginacja produkcyjna i
//! `LogDatabase::search_qsos_advanced`; nowa ścieżka to `core::log_index::query::run_query`.
//! Porównywane są identyczne zbiory `id` i kolejność.
//!
//! Standardowo dziennik ma kilka tysięcy QSO (szybko i lekko na 8 GB RAM). Duże rozmiary są
//! opt-in: `SPLOG_RUN_LOG_INDEX_DIFF=1`, `SPLOG_LOG_INDEX_DIFF_SIZES=50000,200000`
//! (`--release`); wtedy test podaje też pamięć `LogIndex` + internerów.

use splogbook::core::database::{AdvancedQsoFilter, Journal, LogDatabase};
use splogbook::core::log_index::LogIndex;
use splogbook::core::log_index::query::{Drill, LogQuery, QslDrill, SortSpec, run_query};
use splogbook::core::qso::QsoRecord;
use splogbook::gui::drill_filter::{DrillFilter, QslDrillStatus, WorkedSlot};
use splogbook::gui::pagination::{PaginationInput, paginate};
use std::collections::HashSet;

#[path = "support/log_view_oracle.rs"]
mod log_view_oracle;
use log_view_oracle::LogViewOracle;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

const CALLS: &[&str] = &[
    "SP6INA", "SP6INA/P", "SP5ABC", "DL1ABC/M", "9A/SP5X", "SQ9ZZ", "K1ABC", "JA1XYZ", "SP3CCC",
    "G4ABC", "OH2BH", "SP2JA",
];
const BANDS: &[&str] = &["20m", "40m", "20M", "15m", "6m", "2m"];
const MODES: &[&str] = &["CW", "SSB", "FT8", "RTTY", "FT4"];
const COUNTRIES: &[Option<&str>] = &[
    Some("Poland"),
    Some("Germany"),
    Some("poland"),
    Some("Japan"),
    None,
    Some(""),
];
const GRIDS: &[Option<&str>] = &[
    None,
    Some("JO81"),
    Some("jo81ab"),
    Some("KO02MM"),
    Some("PM95"),
];
const NAMES: &[Option<&str>] = &[
    None,
    Some("Mariusz"),
    Some("Łukasz"),
    Some("Żaneta"),
    Some("John"),
    Some("Anna-Maria"),
];
const QTHS: &[Option<&str>] = &[
    None,
    Some("Wrocław"),
    Some("Łódź"),
    Some("Nowa-Wieś"),
    Some("Gdańsk"),
    Some("Berlin"),
];
const COMMENTS: &[Option<&str>] = &[
    None,
    Some("tnx fer QSO 73"),
    Some("100% ok"),
    Some("a_b test"),
    Some("cq/test"),
    Some("zółw na paśmie"),
];

fn synthetic(rng: &mut Rng, n: usize, journal: &str) -> QsoRecord {
    let mut q = QsoRecord::new(*rng.pick(CALLS), *rng.pick(BANDS), *rng.pick(MODES));
    // Tożsamość unikalna przez czas; ~3% złych dat i czasów (`chrono_utc = NULL`).
    let day = 1 + (n as u64 / 86_400) % 28;
    let month = 1 + (n as u64 / (86_400 * 28)) % 12;
    let secs = n as u64 % 86_400;
    q.qso_date = match rng.below(40) {
        0 => "20260230".to_string(),
        1 => "2026-13-01".to_string(),
        2 => format!("2025-{month:02}-{day:02}"),
        _ => format!("{}{month:02}{day:02}", 2020 + rng.below(7)),
    };
    q.time_on = match rng.below(30) {
        0 => format!("{:02}:{:02}", secs / 3600, (secs / 60) % 60),
        1 => "99".to_string(),
        _ => format!("{:02}{:02}{:02}", secs / 3600, (secs / 60) % 60, secs % 60),
    };
    q.country = rng.pick(COUNTRIES).map(str::to_string);
    q.gridsquare = rng.pick(GRIDS).map(str::to_string);
    q.name = rng.pick(NAMES).map(str::to_string);
    q.qth = rng.pick(QTHS).map(str::to_string);
    q.comment = rng.pick(COMMENTS).map(str::to_string);
    q.dxcc = [None, Some(269), Some(230), Some(339)][rng.below(4) as usize];
    q.qsl_rcvd = rng.pick(&["N", "Y", "y"]).to_string();
    q.lotw_qsl_rcvd = rng.pick(&["N", "Y", "V"]).to_string();
    q.eqsl_qsl_rcvd = rng.pick(&["N", "Y", "V"]).to_string();
    q.journal_id = Some(journal.to_string());
    q
}

fn database(dir: &std::path::Path, size: usize) -> LogDatabase {
    let db = LogDatabase::open(dir.join("log.db")).unwrap();
    db.create_journal(&Journal {
        id: "PORT".into(),
        name: "Portable".into(),
        ..Default::default()
    })
    .unwrap();
    let mut rng = Rng(0x10_6D_1D_E7);
    let mut seen = HashSet::new();
    let rows: Vec<QsoRecord> = (0..size)
        .map(|n| synthetic(&mut rng, n, if n % 9 == 0 { "PORT" } else { "DEFAULT" }))
        .filter(|q| seen.insert((q.journal_id.clone(), q.identity().canonical_key())))
        .collect();
    for chunk in rows.chunks(20_000) {
        db.batch_insert_qsos(chunk).unwrap();
    }
    db
}

fn legacy_drill(drill: &Drill) -> DrillFilter {
    match drill {
        Drill::Band(b) => DrillFilter::Band(b.clone()),
        Drill::Mode(m) => DrillFilter::Mode(m.clone()),
        Drill::Country(c) => DrillFilter::Country(c.clone()),
        Drill::Month(m) => DrillFilter::Month(m.clone()),
        Drill::Hour(h) => DrillFilter::Hour(*h),
        Drill::Worked {
            call,
            dxcc,
            band,
            class,
        } => DrillFilter::Worked(WorkedSlot {
            call: call.clone(),
            country: (*dxcc, String::new()),
            band: band.clone(),
            class: *class,
        }),
        Drill::Qsl(QslDrill::Lotw) => DrillFilter::Qsl(QslDrillStatus::Lotw),
        Drill::Qsl(QslDrill::Eqsl) => DrillFilter::Qsl(QslDrillStatus::Eqsl),
        Drill::Qsl(QslDrill::Paper) => DrillFilter::Qsl(QslDrillStatus::Paper),
        Drill::Qsl(QslDrill::None) => DrillFilter::Qsl(QslDrillStatus::None),
    }
}

/// Stara ścieżka: wyrocznia bufora z rzędami w porządku `ORDER_CHRONO_DESC`.
fn legacy_ids(view: &LogViewOracle, query: &LogQuery) -> Vec<i64> {
    let drill = query.drill.as_ref().map(legacy_drill);
    view.sorted_ids(
        &query.quick,
        drill.as_ref(),
        query.sort.column,
        query.sort.ascending,
    )
}

fn journal_view(rows: Vec<QsoRecord>) -> LogViewOracle {
    LogViewOracle::new(rows)
}

fn sorts() -> Vec<SortSpec> {
    (0..=4)
        .flat_map(|column| [false, true].map(|ascending| SortSpec { column, ascending }))
        .collect()
}

/// Szybki filtr: długości 1–6, `/`, `-`, `%`, `_`; polskie znaki od 3 znaków (FTS i GUI składają
/// wielkość liter Unicode; `LIKE` dla 1–2 znaków tylko ASCII — O5).
const QUICK: &[&str] = &[
    "", "S", "6", "/", "-", "%", "_", "SP", "jo", "/P", "20", "cw", "SP6", "INA", "poL", "8ab",
    "fer", "100%", "a_b", "SP6INA", "Łód", "łÓdŹ", "wieś", "ŻAN", "zółw", "na-m", "berl", "9A/S",
    "japan", "73",
];

/// Komórka panelu „zrobione”: stacja albo (bez znaku) każda stacja z kraju.
fn worked(call: Option<&str>, dxcc: u32, band: &str, class: usize) -> Option<Drill> {
    Some(Drill::Worked {
        call: call.map(str::to_string),
        dxcc,
        band: band.to_string(),
        class,
    })
}

fn drills() -> Vec<Option<Drill>> {
    vec![
        None,
        Some(Drill::Band("20m".into())),
        Some(Drill::Mode("cw".into())),
        Some(Drill::Country("POLAND".into())),
        Some(Drill::Country(String::new())),
        Some(Drill::Month("2026-02".into())),
        Some(Drill::Month("202501".into())),
        Some(Drill::Hour(9)),
        Some(Drill::Hour(99)),
        Some(Drill::Qsl(QslDrill::Lotw)),
        Some(Drill::Qsl(QslDrill::Eqsl)),
        Some(Drill::Qsl(QslDrill::Paper)),
        Some(Drill::Qsl(QslDrill::None)),
        worked(Some("SP6INA"), 269, "20m", 0),
        worked(Some("SP6INA"), 269, "40m", 2),
        worked(Some("SP6NOT"), 269, "20m", 0),
        worked(None, 269, "20m", 1),
        worked(None, 230, "15m", 2),
        worked(None, 999, "20m", 0),
    ]
}

fn advanced_filters() -> Vec<AdvancedQsoFilter> {
    let base = AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        ..Default::default()
    };
    let with = |f: &dyn Fn(&mut AdvancedQsoFilter)| {
        let mut filter = base.clone();
        f(&mut filter);
        filter
    };
    vec![
        base.clone(),
        with(&|f| {
            f.date_from = Some("2023-03-01".into());
            f.date_to = Some("20250630".into());
        }),
        with(&|f| f.date_from = Some("2025".into())),
        with(&|f| f.date_to = Some("2026-13".into())),
        with(&|f| f.bands = vec!["20m".into()]),
        with(&|f| f.bands = vec!["20M".into(), "40m".into()]),
        with(&|f| f.modes = vec!["CW".into(), "FT8".into()]),
        with(&|f| f.lotw_confirmed = Some(true)),
        with(&|f| f.eqsl_confirmed = Some(false)),
        with(&|f| f.qsl_rcvd = Some(true)),
        with(&|f| f.callsign_query = Some("sp6".into())),
        with(&|f| f.callsign_query = Some("ab".into())),
        with(&|f| f.callsign_query = Some("100%".into())),
        with(&|f| f.callsign_query = Some("a_b".into())),
        with(&|f| {
            f.callsign_query = Some("mariusz".into());
            f.bands = vec!["20m".into()];
            f.lotw_confirmed = Some(false);
            f.date_from = Some("2022".into());
        }),
    ]
}

/// Cały zestaw porównań dla dziennika `size` QSO; `full` — pełna macierz, inaczej podzbiór.
fn compare(size: usize, full: bool) {
    let dir = tempfile::tempdir().unwrap();
    let db = database(dir.path(), size);
    let index = LogIndex::build(&db, "DEFAULT").unwrap();
    let mut rows = db.get_all_qsos_for_journal("DEFAULT").unwrap();
    rows.reverse();
    assert_eq!(index.len(), rows.len());
    assert!(
        index.entries().any(|e| e.chrono_utc == i64::MIN),
        "the generated log has invalid dates"
    );
    let view = journal_view(rows);
    assert_eq!(view.sorted_ids("", None, 0, false).len(), index.len());
    let new_ids = |query: &LogQuery| -> Vec<i64> {
        run_query(&index, query, &db, &|| false)
            .unwrap()
            .unwrap()
            .ids
    };
    let mut checked = 0usize;
    let quick: Vec<&str> = if full {
        QUICK.to_vec()
    } else {
        QUICK.iter().step_by(3).copied().collect()
    };
    for sort in sorts() {
        for text in &quick {
            let query = LogQuery {
                quick: (*text).to_string(),
                sort,
                ..Default::default()
            };
            assert_eq!(
                new_ids(&query),
                legacy_ids(&view, &query),
                "quick {text:?} {sort:?}"
            );
            checked += 1;
        }
        for drill in drills() {
            for text in ["", "sp", "łód"] {
                let query = LogQuery {
                    quick: text.to_string(),
                    drill: drill.clone(),
                    sort,
                    ..Default::default()
                };
                let new = new_ids(&query);
                let old = legacy_ids(&view, &query);
                assert_eq!(new, old, "drill {drill:?} quick {text:?} {sort:?}");
                // Strony: te same wycinki co paginacja GUI (model centralny F-16).
                let result = splogbook::core::log_index::query::QueryResult {
                    ids: new,
                    revision: 0,
                };
                for page in [0, 1, 7] {
                    let window = paginate(PaginationInput {
                        requested_page: page,
                        page_size: 50,
                        total_items: old.len(),
                    });
                    let start = (page * 50).min(old.len());
                    let end = (start + 50).min(old.len());
                    assert_eq!(result.page(page, 50), &old[start..end]);
                    if start < end {
                        assert_eq!(window.slice_of(&result.ids), Some(&old[start..end]));
                    }
                }
                checked += 1;
            }
            if !full {
                break;
            }
        }
    }
    for filter in advanced_filters() {
        let legacy_rows = db.search_qsos_advanced(&filter).unwrap();
        let legacy_view = journal_view(legacy_rows);
        for sort in if full {
            sorts()
        } else {
            vec![SortSpec::default()]
        } {
            for text in ["", "sp6", "a"] {
                let query = LogQuery {
                    quick: text.to_string(),
                    advanced: Some(filter.clone()),
                    sort,
                    ..Default::default()
                };
                assert_eq!(
                    new_ids(&query),
                    legacy_ids(&legacy_view, &query),
                    "advanced {filter:?} quick {text:?} {sort:?}"
                );
                checked += 1;
            }
        }
    }
    println!(
        "LOG INDEX DIFF {size} QSO (journal {}): {checked} query combinations identical; \
         LogIndex + interners {:.1} MB",
        index.len(),
        index.memory_bytes() as f64 / 1_048_576.0
    );
}

#[test]
fn v150_li_differential_vec_vs_log_index() {
    compare(4_000, true);
}

#[test]
fn v150_li_differential_large_opt_in() {
    if std::env::var("SPLOG_RUN_LOG_INDEX_DIFF").as_deref() != Ok("1") {
        eprintln!("SKIPPED (opt-in): SPLOG_RUN_LOG_INDEX_DIFF=1 runs 50k/200k (use --release)");
        return;
    }
    let sizes: Vec<usize> = std::env::var("SPLOG_LOG_INDEX_DIFF_SIZES")
        .unwrap_or_else(|_| "50000,200000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    for size in sizes {
        compare(size, size <= 50_000);
    }
}

/// Pamięć `LogIndex` + internerów dla dużych dzienników (opt-in razem z testem różnicowym;
/// `SPLOG_LOG_INDEX_MEMORY_SIZES`, domyślnie `200000,500000`). Próg budżetu: ≤ 32 MB przy 500k.
#[test]
fn v150_li_memory_budget_opt_in() {
    if std::env::var("SPLOG_RUN_LOG_INDEX_DIFF").as_deref() != Ok("1") {
        eprintln!("SKIPPED (opt-in): SPLOG_RUN_LOG_INDEX_DIFF=1 measures 200k/500k");
        return;
    }
    let sizes: Vec<usize> = std::env::var("SPLOG_LOG_INDEX_MEMORY_SIZES")
        .unwrap_or_else(|_| "200000,500000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    for size in sizes {
        let dir = tempfile::tempdir().unwrap();
        let db = LogDatabase::open(dir.path().join("log.db")).unwrap();
        // Rozkład znaków jak w raporcie bazowym: ~11/40 rozmiaru różnych znaków.
        let distinct = size * 11 / 40;
        let mut rng = Rng(0x5EED_CA11);
        let rows: Vec<QsoRecord> = (0..size)
            .map(|n| {
                let mut q = QsoRecord::new(
                    format!("S{}{}", rng.below(10), rng.below(distinct as u64)),
                    *rng.pick(BANDS),
                    *rng.pick(MODES),
                );
                q.qso_date = format!(
                    "20{:02}{:02}{:02}",
                    10 + n / 40_000 % 16,
                    1 + n % 12,
                    1 + n % 28
                );
                q.time_on = format!("{:02}{:02}{:02}", n % 24, n / 24 % 60, n / 1440 % 60);
                q.gridsquare = Some(format!("JO{:02}", rng.below(100)));
                q.country = Some(format!("Country {}", rng.below(340)));
                q.dxcc = Some(rng.below(340) as u32);
                q.journal_id = Some("DEFAULT".into());
                q
            })
            .collect();
        let mut seen = HashSet::new();
        let rows: Vec<QsoRecord> = rows
            .into_iter()
            .filter(|q| seen.insert(q.identity().canonical_key()))
            .collect();
        for chunk in rows.chunks(20_000) {
            db.batch_insert_qsos(chunk).unwrap();
        }
        drop(rows);
        let started = std::time::Instant::now();
        let index = LogIndex::build(&db, "DEFAULT").unwrap();
        let mb = index.memory_bytes() as f64 / 1_048_576.0;
        println!(
            "LOG INDEX MEMORY {} QSO: LogIndex + interners {mb:.1} MB ({} distinct calls), build {:?}",
            index.len(),
            index.interners().call.len(),
            started.elapsed()
        );
        if size >= 500_000 {
            assert!(mb <= 32.0, "budget: {mb:.1} MB > 32 MB");
        }
    }
}
