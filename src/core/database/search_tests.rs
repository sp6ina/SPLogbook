// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy filtra zaawansowanego `v1.5.0` #7 (7B.2): FTS5 = `LIKE` (ASCII), próg tekstu w
//! znakach, strony `LIMIT/OFFSET` i keyset z ogonem `chrono_utc IS NULL`. Wyłącznie
//! `:memory:`.

use super::search::{QsoCursor, QsoPageStart, advanced_conditions};
use super::{AdvancedQsoFilter, LogDatabase};
use crate::core::qso::QsoRecord;

fn qso(call: &str, date: &str, time: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = date.to_string();
    q.time_on = time.to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q
}

fn ids(rows: &[QsoRecord]) -> Vec<i64> {
    rows.iter().map(|q| q.id.unwrap()).collect()
}

fn text_filter(text: &str) -> AdvancedQsoFilter {
    AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        callsign_query: Some(text.into()),
        ..Default::default()
    }
}

/// Wyrocznia `LIKE` (ASCII bez wielkości liter) na znaku, imieniu i komentarzu.
fn like_oracle(db: &LogDatabase, text: &str) -> Vec<i64> {
    let needle = text.trim().to_ascii_uppercase();
    let all = db
        .search_qsos_advanced(&AdvancedQsoFilter {
            journal_id: Some("DEFAULT".into()),
            ..Default::default()
        })
        .unwrap();
    all.iter()
        .filter(|q| {
            [Some(&q.callsign), q.name.as_ref(), q.comment.as_ref()]
                .into_iter()
                .flatten()
                .any(|v| v.to_ascii_uppercase().contains(&needle))
        })
        .map(|q| q.id.unwrap())
        .collect()
}

fn special_db() -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    let rows: [(&str, Option<&str>, Option<&str>); 12] = [
        ("SP6INA/P", Some("Mariusz"), Some("portable")),
        ("DL1ABC", Some("Hans"), Some("-AB test")),
        ("G4XYZ", Some("say \"x\" now"), None),
        ("K1AAA", None, Some("A OR B")),
        ("JA1BBB", Some("NEAR(x)"), Some("col:x here")),
        ("VK2CCC", Some("x* star"), Some("^ab caret")),
        ("W1AW", Some("100% sure"), Some("a_b c")),
        ("OH2DDD", Some("plain"), Some("100 percent ab")),
        ("SP5EEE", Some("ŁÓDŹ"), Some("łódź team")),
        ("F5FFF", Some("abc"), Some("AXB")),
        ("SP6INB", Some("x"), Some("aab")),
        ("I1GGG", Some("Nearby"), Some("col x")),
    ];
    for (n, (call, name, comment)) in rows.iter().enumerate() {
        let mut q = qso(call, "20261201", &format!("12{n:02}00"));
        q.name = name.map(str::to_string);
        q.comment = comment.map(str::to_string);
        db.insert_qso(&q).unwrap();
    }
    db
}

#[test]
fn v150_advanced_fts_equals_like_on_ascii_including_query_syntax() {
    let db = special_db();
    // Znaki składni FTS5 i LIKE: ≥ 3 znaki — `qso_fts`, krótsze — `LIKE`; zawsze = wyrocznia.
    for text in [
        "SP6INA/P",
        "-AB",
        "\"x\"",
        "A OR B",
        "NEAR(",
        "col:x",
        "x*",
        "^ab",
        "100%",
        "a_b",
        "sp6",
        "INA/",
        "100",
        "OR B",
        "near",
        "AB ",
        "  ab test ",
        "zzz",
        "ab",
        "%",
        "_",
        "a_",
        "-A",
        "\\",
    ] {
        let (conditions, _) = advanced_conditions(&text_filter(text));
        let fts = conditions.iter().any(|c| c.contains("qso_fts"));
        assert_eq!(
            fts,
            text.trim().chars().count() >= 3,
            "{text:?}: FTS5 from 3 characters, LIKE below"
        );
        let got = ids(&db.search_qsos_advanced(&text_filter(text)).unwrap());
        assert_eq!(got, like_oracle(&db, text), "{text:?} (fts = {fts})");
    }
}

#[test]
fn v150_advanced_text_threshold_counts_characters_not_bytes() {
    let db = special_db();
    // „Łó” ma 2 znaki (4 bajty): `LIKE` (FTS `trigram` nie znalazłby nic dla 2 znaków).
    let two = text_filter("Łó");
    let (conditions, _) = advanced_conditions(&two);
    assert!(conditions.iter().all(|c| !c.contains("qso_fts")));
    let found = db.search_qsos_advanced(&two).unwrap();
    assert_eq!(
        found
            .iter()
            .map(|q| q.callsign.as_str())
            .collect::<Vec<_>>(),
        ["SP5EEE"],
        "uppercased LIKE matches the stored ŁÓDŹ"
    );
    // 3 znaki spoza ASCII: FTS bez rozróżniania wielkości liter (O9, jak ścieżka GUI).
    let three = text_filter("łód");
    let (conditions, _) = advanced_conditions(&three);
    assert!(conditions.iter().any(|c| c.contains("qso_fts")));
    assert_eq!(
        db.search_qsos_advanced(&three)
            .unwrap()
            .iter()
            .map(|q| q.callsign.as_str())
            .collect::<Vec<_>>(),
        ["SP5EEE"]
    );
}

/// Dziennik z rekordami bez `chrono_utc` (ogon), wspólnymi znacznikami czasu i drugim
/// dziennikiem.
fn paging_db() -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&super::Journal {
        id: "OTHER".into(),
        name: "Other".into(),
        ..Default::default()
    })
    .unwrap();
    for n in 0..230u32 {
        let date = if n % 9 == 0 {
            "20260230".to_string() // `chrono_utc = NULL`
        } else {
            format!("2026{:02}{:02}", 1 + n % 12, 1 + n % 28)
        };
        let mut q = qso(
            &format!("SP{}P{n}", n % 7),
            &date,
            &format!("{:02}0000", n % 3),
        );
        q.band = ["20m", "40m"][(n % 2) as usize].to_string();
        q.comment = Some(if n % 4 == 0 { "paging text" } else { "other" }.to_string());
        if n % 11 == 0 {
            q.journal_id = Some("OTHER".into());
        }
        db.insert_qso(&q).unwrap();
    }
    db
}

fn walk_keyset(db: &LogDatabase, filter: &AdvancedQsoFilter, limit: usize) -> Vec<i64> {
    let mut out = Vec::new();
    let mut start = QsoPageStart::Offset(0);
    for _ in 0..1000 {
        let page = db.search_qsos_page(filter, start, limit).unwrap();
        assert!(page.rows.len() <= limit);
        out.extend(ids(&page.rows));
        match page.next {
            Some(cursor) => {
                assert_eq!(page.rows.len(), limit, "a cursor only after a full page");
                start = QsoPageStart::After(cursor);
            }
            None => return out,
        }
    }
    panic!("keyset walk did not end");
}

#[test]
fn v150_search_pages_offset_and_keyset_cover_the_result_exactly_once() {
    let db = paging_db();
    let base = AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        ..Default::default()
    };
    let filters = [
        base.clone(),
        AdvancedQsoFilter {
            bands: vec!["40m".into()],
            ..base.clone()
        },
        AdvancedQsoFilter {
            callsign_query: Some("paging".into()),
            ..base.clone()
        },
        AdvancedQsoFilter {
            callsign_query: Some("P1".into()),
            ..base.clone()
        },
        AdvancedQsoFilter {
            callsign_query: Some("nothing-here".into()),
            ..base.clone()
        },
    ];
    for filter in &filters {
        let full = ids(&db.search_qsos_advanced(filter).unwrap());
        for limit in [1, 7, 10, full.len().max(1)] {
            assert_eq!(
                walk_keyset(&db, filter, limit),
                full,
                "keyset {limit} {filter:?}"
            );
            for page in 0..=full.len() / limit {
                let got = db
                    .search_qsos_page(filter, QsoPageStart::Offset(page * limit), limit)
                    .unwrap();
                let end = ((page + 1) * limit).min(full.len());
                let expected = &full[(page * limit).min(full.len())..end];
                assert_eq!(ids(&got.rows), expected, "offset page {page}");
                assert_eq!(got.next.is_some(), end < full.len(), "LIMIT + 1 lookahead");
            }
        }
    }
    // Dokładna wielokrotność limitu: ostatnia strona bez kursora (nie ma pustej strony).
    let full = ids(&db.search_qsos_advanced(&base).unwrap());
    let exact = full.len() / 10 * 10;
    assert!(exact > 0);
    let last = db
        .search_qsos_page(&base, QsoPageStart::Offset(exact - 10), 10)
        .unwrap();
    assert_eq!(last.next.is_some(), exact < full.len());
    // Ogon NULL: kursor w części bez daty ma `chrono = None`.
    let nulls = db
        .search_qsos_page(&base, QsoPageStart::Offset(full.len() - 3), 2)
        .unwrap();
    assert_eq!(nulls.next.map(|c| c.chrono), Some(None));
}

#[test]
fn v150_keyset_paging_survives_inserts_and_deletes_between_pages() {
    let db = paging_db();
    let base = AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        ..Default::default()
    };
    let before = ids(&db.search_qsos_advanced(&base).unwrap());
    let first = db
        .search_qsos_page(&base, QsoPageStart::Offset(0), 25)
        .unwrap();
    let cursor = first.next.unwrap();
    // Nowe QSO (nowsze) i usunięcie wiersza z dalszej części — między stronami.
    db.insert_qso(&qso("SP9NEW", "20301231", "235959")).unwrap();
    let doomed = before[60];
    db.delete_qso(doomed).unwrap();
    let mut rest = Vec::new();
    let mut start = QsoPageStart::After(cursor);
    loop {
        let page = db.search_qsos_page(&base, start, 25).unwrap();
        rest.extend(ids(&page.rows));
        match page.next {
            Some(c) => start = QsoPageStart::After(c),
            None => break,
        }
    }
    let expected: Vec<i64> = before[25..]
        .iter()
        .copied()
        .filter(|id| *id != doomed)
        .collect();
    assert_eq!(
        rest, expected,
        "no duplicates, no gaps, the new QSO is not mixed in"
    );
    let _ = QsoCursor {
        chrono: None,
        id: 1,
    };
}

/// `10B.1a` (`A-LOW-01` / `C-05`): `\0` i inne znaki sterujące w tekście wyszukiwania nie
/// psują frazy FTS5 (wcześniej: niedomknięty cudzysłów → błąd SQLite), tekst jest ograniczony
/// do `MAX_SEARCH_TEXT_CHARS`, a powtórzone pasma / emisje nie mnożą parametrów.
#[test]
fn a_low_01_control_characters_and_long_text_do_not_break_fts() {
    use super::qso_store::{MAX_SEARCH_TEXT_CHARS, fts_phrase, sanitize_search_text};
    let db = LogDatabase::open_in_memory().unwrap();
    let id = db.insert_qso(&qso("SP6INA", "20261201", "1200")).unwrap();
    assert_eq!(fts_phrase("SP6\0INA").as_deref(), Some("\"SP6INA\""));
    assert_eq!(fts_phrase("\0\t\u{7}"), None);
    assert_eq!(db.fts_match_ids("SP6\0INA").unwrap(), vec![id]);
    for text in ["SP6\0INA", "abc\0def", "\0", "SP\0", "\u{1b}[31mSP6"] {
        db.search_qsos_advanced(&text_filter(text))
            .unwrap_or_else(|e| panic!("{text:?}: {e}"));
    }
    assert_eq!(
        ids(&db.search_qsos_advanced(&text_filter("SP6\0INA")).unwrap()),
        vec![id]
    );
    let long = "A".repeat(10 * MAX_SEARCH_TEXT_CHARS);
    assert_eq!(
        sanitize_search_text(&long).chars().count(),
        MAX_SEARCH_TEXT_CHARS
    );
    assert_eq!(
        ids(&db.search_qsos_advanced(&text_filter(&long)).unwrap()),
        Vec::<i64>::new()
    );

    let repeated = AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        bands: vec!["20m".into(); 50],
        modes: vec!["CW".into(), "CW".into()],
        ..Default::default()
    };
    let (conditions, values) = advanced_conditions(&repeated);
    assert_eq!(
        values.len(),
        3,
        "journal + one band + one mode: {conditions:?}"
    );
    assert_eq!(ids(&db.search_qsos_advanced(&repeated).unwrap()), vec![id]);
}

/// Filtry „potwierdzone w QRZ” i „jest w logu drugiej stacji” dają to samo z SQL i z indeksu.
#[test]
fn v160_4b_the_service_filters_match_sql_and_index() {
    use crate::core::upload_state::{CLUBLOG_MATCH, QRZ_CONFIRMED};
    for field in [QRZ_CONFIRMED, CLUBLOG_MATCH] {
        service_filter(field);
    }
}

fn service_filter(field: &str) {
    let qrz = field == crate::core::upload_state::QRZ_CONFIRMED;
    let db = LogDatabase::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (call, status) in [("K1AA", Some("Y")), ("K2BB", Some("N")), ("K3CC", None)] {
        let mut qso = QsoRecord::new(call, "20m", "CW");
        qso.qso_date = "20261201".into();
        qso.time_on = "1200".into();
        if let Some(status) = status {
            qso.extra_fields.push((field.to_string(), status.into()));
        }
        ids.push(db.insert_qso(&qso).unwrap());
    }
    let found = |wanted| {
        let filter = AdvancedQsoFilter {
            qrz_confirmed: qrz.then_some(wanted),
            clublog_match: (!qrz).then_some(wanted),
            journal_id: Some("DEFAULT".into()),
            ..AdvancedQsoFilter::default()
        };
        let mut found: Vec<i64> = db
            .search_qsos_advanced(&filter)
            .unwrap()
            .iter()
            .filter_map(|qso| qso.id)
            .collect();
        found.sort_unstable();
        found
    };
    assert_eq!(found(true), ids[..1]);
    assert_eq!(found(false), ids[1..]);
    assert_eq!(db.marked_ids("DEFAULT", field).unwrap(), ids[..1]);
}

/// Eksport REST to jeden obraz bazy: rdzeń QSO i jego pola dodatkowe są z tej samej chwili, choć
/// ktoś w tym czasie zapisuje.
#[test]
fn v160_7b_an_export_never_mixes_two_versions_of_a_qso() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let db = LogDatabase::open(&path).unwrap();
    let version = |n: usize| QsoRecord {
        comment: Some(format!("v{n}")),
        extra_fields: vec![("APP_TEST_VERSION".to_string(), format!("v{n}"))],
        ..qso("SP1AAA", "20261224", "000000")
    };
    let id = db.insert_qso(&version(0)).unwrap();
    let filler: Vec<QsoRecord> = (0..3000)
        .map(|n| qso("SP2BBB", "20261225", &format!("{n:06}")))
        .collect();
    db.batch_insert_qsos(&filler).unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let writer = LogDatabase::open(&path).unwrap();
            let mut n = 1;
            while !stop.load(Ordering::Relaxed) {
                writer.update_qso(id, &version(n)).unwrap();
                n += 1;
            }
        });
        let mixed = (0..60).find_map(|n| {
            let list = if n % 2 == 0 {
                db.get_all_qsos_for_journal_with_extras("DEFAULT")
            } else {
                db.search_qsos_for_export(&AdvancedQsoFilter {
                    journal_id: Some("DEFAULT".into()),
                    ..Default::default()
                })
            };
            let list = list.unwrap();
            let seen = list.into_iter().find(|qso| qso.id == Some(id)).unwrap();
            let extra = seen.extra_fields.first().map(|(_, value)| value.clone());
            (seen.comment != extra).then_some((seen.comment, extra))
        });
        stop.store(true, Ordering::Relaxed);
        assert_eq!(mixed, None);
    });
}

/// `RG-2-MED-02`: CSV bierze wiersz i jego pola dodatkowe z jednej chwili.
#[test]
fn v160_7c_a_csv_export_never_mixes_two_versions_of_a_qso() {
    use crate::core::csv_export::{CsvColumn, CsvDelimiter};
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let db = LogDatabase::open(&path).unwrap();
    let version = |n: usize| QsoRecord {
        comment: Some(format!("V{n}")),
        extra_fields: vec![("DARC_DOK".to_string(), format!("V{n}"))],
        ..qso("SP1AAA", "20261224", "000000")
    };
    let id = db.insert_qso(&version(0)).unwrap();
    let filler: Vec<QsoRecord> = (0..3000)
        .map(|n| QsoRecord {
            extra_fields: vec![("DARC_DOK".to_string(), "A01".to_string())],
            ..qso("SP2BBB", "20261225", &format!("{n:06}"))
        })
        .collect();
    db.batch_insert_qsos(&filler).unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let writer = LogDatabase::open(&path).unwrap();
            let mut n = 1;
            while !stop.load(Ordering::Relaxed) {
                writer.update_qso(id, &version(n)).unwrap();
                n += 1;
            }
        });
        let columns = [CsvColumn::Comment, CsvColumn::Dok];
        let mixed = (0..60).find_map(|_| {
            let mut file = Vec::new();
            let only = |qso: &QsoRecord| qso.id == Some(id);
            db.export_journal_csv(
                "DEFAULT",
                &columns,
                CsvDelimiter::Comma,
                false,
                only,
                &mut file,
            )
            .unwrap();
            let line = String::from_utf8(file).unwrap();
            let (comment, dok) = line.trim().split_once(',').unwrap();
            (comment != dok).then(|| line.clone())
        });
        stop.store(true, Ordering::Relaxed);
        assert_eq!(mixed, None);
    });
}
